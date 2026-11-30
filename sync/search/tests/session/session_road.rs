use std::fmt::Debug;

use exact_sync_api::{
    Availability, Dismissed, Edit, Handle, Installed, Intent, Limits, Poll, Port, Rows, Session,
    Stored, Write, Written,
};
use exact_sync_client::ReferenceClient;
use exact_sync_reference::{Limits as ServerLimits, Server};
use exact_sync_search::{
    judge::rows_after,
    store::Contents,
    wire::{self, Reply},
};

pub(super) trait RoadStore {
    type Port: Port<Error: Debug + PartialEq>;

    fn port(&self) -> Self::Port;
    fn contents(&self) -> Contents;
}

pub(crate) const INCARNATION: u64 = 7;
pub(crate) const INSTALLATION: [u8; 16] = [1; 16];
pub(super) const OTHER_INSTALLATION: [u8; 16] = [2; 16];
pub(crate) const LIMITS: Limits = Limits {
    run: 8,
    kept: 16,
    rows: 16,
    gone: 16,
    pending: 16,
};

#[derive(Clone, Copy, Debug)]
enum RoadStep {
    Add,
    Replace,
    Send,
    Remove,
    SaveRefusal,
    Deliver,
}

const ROAD_A: [RoadStep; 6] = [
    RoadStep::Add,
    RoadStep::Replace,
    RoadStep::Send,
    RoadStep::Remove,
    RoadStep::SaveRefusal,
    RoadStep::Deliver,
];

const ROAD_B: [RoadStep; 5] = [
    RoadStep::Add,
    RoadStep::Replace,
    RoadStep::Send,
    RoadStep::Remove,
    RoadStep::Deliver,
];

const ROAD_STEPS: usize = ROAD_A.len() + ROAD_B.len();
const FINAL_ROUNDS: usize = 2;
pub(super) const ROAD_END: usize = ROAD_STEPS + FINAL_ROUNDS * 2 * 2;

#[derive(Default)]
struct Carrier {
    key: Vec<u8>,
    reply: Option<Vec<u8>>,
}

impl Carrier {
    fn step<P: Port<Error: Debug + PartialEq>>(
        &mut self,
        step: RoadStep,
        host: &mut Session<ReferenceClient, P>,
        server: &mut Server,
        id: [u8; 16],
    ) {
        let expected_number = match step {
            RoadStep::Add => {
                let Written::Saved {
                    handle,
                    key: Some(key),
                } = host.write(&add_at(id, 1), &[])
                else {
                    panic!("add should produce its key");
                };
                assert_eq!(
                    handle,
                    Handle {
                        installation: id,
                        number: 1
                    }
                );
                assert_eq!(key, wire::note_key(&id, 1));
                self.key = key;
                return;
            }
            RoadStep::Replace => 2,
            RoadStep::Remove => 3,
            RoadStep::SaveRefusal => 4,
            RoadStep::Send => {
                assert_eq!(host.waiting(), Some(2));
                assert!(self.reply.is_none());
                self.reply = Some(server.request(&host.request().unwrap()));
                assert_eq!(host.waiting(), Some(2));
                return;
            }
            RoadStep::Deliver => {
                let reply = self.reply.take().expect("request has been sent");
                assert_eq!(host.install(&reply), Installed::Installed);
                assert_eq!(host.waiting(), Some(if id == INSTALLATION { 2 } else { 1 }));
                return;
            }
        };
        let intent = match step {
            RoadStep::Replace => Intent::Replace {
                key: self.key.clone(),
                title: b"second".to_vec(),
            },
            RoadStep::Remove => Intent::Remove {
                key: self.key.clone(),
            },
            RoadStep::SaveRefusal => refused_add(expected_number),
            _ => unreachable!("steps without a new action return above"),
        };
        let handle = Handle {
            installation: id,
            number: expected_number,
        };
        assert!(
            matches!(host.write(&intent, &[]), Written::Saved { handle: h, .. } if h == handle)
        );
        assert_eq!(host.poll(handle), Some(Ok(Poll::Pending)));
        if matches!(step, RoadStep::Remove) {
            assert!(host.window().unwrap().iter().all(|row| row.key != self.key));
        }
    }
}

pub(super) fn road<S: RoadStore>(ports: [S; 2], mask: u16, restart_before: Option<usize>) {
    let ids = [INSTALLATION, OTHER_INSTALLATION];
    let start = || {
        std::array::from_fn::<_, 2, _>(|i| {
            let mut host = Session::open(ports[i].port(), INCARNATION, ids[i], LIMITS);
            assert_eq!(host.certify(), Availability::Ready);
            host
        })
    };
    let restart = |hosts| {
        drop(hosts);
        let hosts = start();
        for (host, port) in hosts.iter().zip(&ports) {
            assert_reads(host, &port.contents().stored);
        }
        hosts
    };
    let mut hosts = start();
    let mut carriers = [Carrier::default(), Carrier::default()];
    let mut server = road_server();

    let mut positions = [0; 2];
    let steps = [ROAD_A.as_slice(), ROAD_B.as_slice()];
    for turn in 0..ROAD_STEPS {
        if restart_before == Some(turn) {
            hosts = restart(hosts);
        }
        let i = usize::from(mask & (1 << turn) == 0);
        let step = steps[i][positions[i]];
        positions[i] += 1;
        carriers[i].step(step, &mut hosts[i], &mut server, ids[i]);
    }
    assert_eq!(positions, [ROAD_A.len(), ROAD_B.len()]);

    let mut turn = ROAD_STEPS;
    for _ in 0..FINAL_ROUNDS {
        for i in 0..hosts.len() {
            if restart_before == Some(turn) {
                hosts = restart(hosts);
            }
            let packet = server.request(&hosts[i].request().unwrap());
            turn += 1;
            if restart_before == Some(turn) {
                hosts = restart(hosts);
            }
            assert!(matches!(
                hosts[i].install(&packet),
                Installed::Installed | Installed::NothingNew
            ));
            turn += 1;
        }
    }
    assert_eq!(turn, ROAD_END);
    if restart_before == Some(ROAD_END) {
        hosts = restart(hosts);
    }
    assert_road_endpoint(mask, &ports, &server);

    let [author, other] = &mut hosts;
    assert_eq!(author.waiting(), Some(0));
    assert_eq!(other.waiting(), Some(0));
    let window = vec![exact_sync_api::ViewRow {
        key: b"shared".to_vec(),
        row: wire::encode_row(b"unchanged", b""),
        pending: false,
    }];
    assert_eq!(author.window().as_ref(), Some(&window));
    assert_eq!(other.window().as_ref(), Some(&window));
    assert_eq!(other.writes(), Some(vec![]));
    let refusal = handle(4);
    assert_eq!(other.poll(refusal), Some(Ok(Poll::NotThisStores)));
    let refusal_bytes = wire::encode_op(
        0,
        &wire::note_key(&INSTALLATION, refusal.number),
        Some(&[b'x'; 65]),
    )
    .unwrap();
    assert_eq!(
        author.writes(),
        Some(vec![Write {
            handle: refusal,
            refused: Some(1),
            operation: refusal_bytes.clone(),
        }])
    );
    let keep_text = Edit {
        key: b"refused-text".to_vec(),
        value: Some(refusal_bytes.clone()),
    };
    assert_eq!(author.dismiss(refusal, &[keep_text]), Dismissed::Dismissed);
    assert_eq!(author.poll(refusal), Some(Ok(Poll::Settled)));
    assert_eq!(author.writes(), Some(vec![]));
    assert_eq!(author.window().as_ref(), Some(&window));
    assert_eq!(
        ports[0]
            .contents()
            .device_only
            .get(b"refused-text".as_slice()),
        Some(&refusal_bytes)
    );
    assert_eq!(author.dismiss(refusal, &[draft(1)]), Dismissed::NotKept);
    assert!(!ports[0]
        .contents()
        .device_only
        .contains_key(b"draft".as_slice()));
}

// Seed: acknowledge a refresh in memory without committing it to the store.
fn assert_road_endpoint(mask: u16, ports: &[impl RoadStore; 2], server: &Server) {
    let (position, rows) = observe_road_end(server);
    for (i, port) in ports.iter().enumerate() {
        let stored = port.contents().stored;
        assert_eq!(stored.position, position, "road mask {mask}, store {i}");
        assert_eq!(stored.confirmed, rows, "road mask {mask}, store {i}");
        assert_eq!(stored.last_saved(), [4, 3][i]);
        assert_eq!(stored.frontier(), [4, 3][i]);
        assert!(stored.pending.is_empty());
        assert_eq!(stored.kept.len(), usize::from(i == 0));
        if i == 0 {
            assert_eq!(stored.kept[&4].reason, 1);
            assert_eq!(
                stored.kept[&4].operation,
                caller_operation(&refused_add(4)).1
            );
        }
    }
}

pub(crate) fn road_server() -> Server {
    let mut server = server();
    server.register(OTHER_INSTALLATION);
    let anchor = wire::encode_op(0, b"shared", Some(b"unchanged")).unwrap();
    assert_eq!(server.other(&anchor), [1]);
    server
}

#[allow(dead_code)]
pub(crate) fn finish_second_device<P: Port<Error: Debug + PartialEq>>(
    port: P,
    server: &mut Server,
) -> Session<ReferenceClient, P> {
    let mut host = Session::open(port, INCARNATION, OTHER_INSTALLATION, LIMITS);
    assert_eq!(host.certify(), Availability::Ready);
    let mut carrier = Carrier::default();
    for step in ROAD_B {
        carrier.step(step, &mut host, server, OTHER_INSTALLATION);
    }
    host
}

pub(crate) fn observe_road_end(server: &Server) -> (u64, Rows) {
    let installation = [9; 16];
    let mut observer = server.clone();
    observer.register(installation);
    let request = wire::Request {
        incarnation: INCARNATION,
        installation,
        base: 0,
        acknowledged: 0,
        first: 1,
        chain: wire::chain0(&installation, INCARNATION),
        ops: vec![],
    };
    let packet = observer.request(&wire::encode_request(&request));
    let Reply::Response(reference) = wire::decode_reply(&packet, LIMITS.rows, LIMITS.kept) else {
        panic!("the independent observer must get a readable response");
    };
    assert_eq!(reference.position, 8);
    let rows = rows_after(&Rows::new(), &reference);
    assert_eq!(
        rows,
        [(b"shared".to_vec(), wire::encode_row(b"unchanged", b""))].into()
    );
    (reference.position, rows)
}

pub(super) fn road_masks() -> impl Iterator<Item = u16> {
    (0..1_u16 << ROAD_STEPS).filter(|mask| mask.count_ones() as usize == ROAD_A.len())
}

pub(crate) fn add() -> Intent {
    add_at(INSTALLATION, 1)
}

pub(crate) fn add_at(installation: [u8; 16], number: u64) -> Intent {
    Intent::Add {
        key: wire::note_key(&installation, number),
        title: b"first".to_vec(),
    }
}

pub(crate) fn draft(value: u8) -> Edit {
    Edit {
        key: b"draft".to_vec(),
        value: Some(vec![value]),
    }
}

pub(crate) fn handle(number: u64) -> Handle {
    Handle {
        installation: INSTALLATION,
        number,
    }
}

pub(crate) fn assert_reads<P: Port>(host: &Session<ReferenceClient, P>, stored: &Stored) {
    let folded = wire::fold(
        &stored.confirmed,
        stored.pending.values().map(Vec::as_slice),
        LIMITS.rows,
    );
    assert_eq!(host.window(), Some(wire::view(&stored.confirmed, &folded)));
    let installation = stored.head.as_ref().unwrap().installation;
    let expected: Vec<_> = stored
        .kept
        .iter()
        .map(|(&number, record)| (number, Some(record.reason), &record.operation))
        .chain(
            stored
                .pending
                .iter()
                .map(|(&number, op)| (number, None, op)),
        )
        .map(|(number, refused, operation)| Write {
            handle: Handle {
                installation,
                number,
            },
            refused,
            operation: operation.clone(),
        })
        .collect();
    assert_eq!(host.writes(), Some(expected));
    assert_eq!(host.waiting(), Some(stored.pending.len() as u64));
}

pub(crate) fn server() -> Server {
    let mut server = Server::start(
        INCARNATION,
        ServerLimits {
            run: LIMITS.run,
            kept: LIMITS.kept,
            rows: LIMITS.rows,
            gone: LIMITS.gone,
        },
        0,
    );
    server.register(INSTALLATION);
    server
}

pub(crate) fn refused_add(number: u64) -> Intent {
    Intent::Add {
        key: wire::note_key(&INSTALLATION, number),
        title: vec![b'x'; 65],
    }
}

pub(crate) fn caller_operation(intent: &Intent) -> (Option<Vec<u8>>, Vec<u8>) {
    match intent {
        Intent::Add { key, title } => {
            let bytes = wire::encode_op(0, key, Some(title)).unwrap();
            (Some(key.clone()), bytes)
        }
        Intent::Replace { key, title } => (None, wire::encode_op(1, key, Some(title)).unwrap()),
        Intent::Remove { key } => (None, wire::encode_op(2, key, None).unwrap()),
        Intent::Append { .. } => unreachable!("the matrix chooses add, replace and remove"),
    }
}
