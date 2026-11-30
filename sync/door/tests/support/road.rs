use super::*;
use exact_sync_api::{Dismissed, Handle, Write as SavedWrite};
use std::collections::BTreeSet;

#[derive(Debug, PartialEq)]
enum Response {
    Collection(usize, CollectionReply),
    Install(Installed<Error>),
    Dismiss(Dismissed<Error>),
}

#[derive(Debug, PartialEq, Eq)]
struct Exchange {
    request: Vec<u8>,
    reply: Vec<u8>,
}

enum Delivery {
    Arrived,
    Lost,
}

struct Host<'a, D: StoreDirectory> {
    door: Door<'a, D, usize>,
    posted: usize,
    pending: BTreeSet<usize>,
    send_due: bool,
}

impl<'a, D: StoreDirectory> Host<'a, D> {
    fn launch(directory: D, path: &Path, config: Partition<'a>) -> Self {
        Self {
            door: Door::launch(directory, path, config, APP_COLLECTION).unwrap(),
            posted: 0,
            pending: BTreeSet::new(),
            send_due: false,
        }
    }

    fn relaunch(self, directory: D, path: &Path, config: Partition<'a>) -> Self {
        assert!(self.pending.is_empty());
        assert!(!self.send_due);
        drop(self.door);
        Self {
            door: Door::launch(directory, path, config, APP_COLLECTION).unwrap(),
            ..self
        }
    }

    fn run(
        &mut self,
        mut link: Option<(&mut Server, Delivery)>,
        timer: bool,
        expected: &[Response],
    ) -> (Vec<Response>, Option<Exchange>) {
        self.send_due |= timer; // The timer polls even when there are no local writes.
                                // Allow a single paced recovery round. A definitely unsaved call goes through step.
        let mut recovered = if timer
            && !self.door.retired()
            && !self.door.active()
            && (self.door.held().is_some()
                || matches!(self.door.availability(), Availability::Failed(_)))
        {
            self.door.recover()
        } else {
            None
        };
        let mut answers = Vec::new();
        let mut exchange = None;
        loop {
            // Deliver any recovery answer first, then drain the queue that was behind it.
            while let Some(answer) = recovered.take().or_else(|| self.door.step()) {
                answers.push(match answer {
                    Stepped::Collection { capability, reply } => {
                        assert!(
                            self.pending.remove(&capability),
                            "each capability answers once"
                        );
                        // A committed edit schedules a send, even if transport is paused.
                        self.send_due |= matches!(
                            reply,
                            CollectionReply::Edited(EditDelivery::Answer(
                                EditReply::Committed { .. }
                            ))
                        );
                        Response::Collection(capability, reply)
                    }
                    Stepped::Installed(reply) => Response::Install(reply),
                    Stepped::Dismissed(reply) => Response::Dismiss(reply),
                    _ => panic!("unexpected answer {answer:?}"),
                });
            }
            if self.door.active() {
                continue; // A slice or the first busy attempt can return no answer.
            }
            if self.door.retired() || self.door.held().is_some() || !self.send_due {
                break; // A held call waits for its recovery timer. A retired door has drained.
            }
            let Some((server, delivery)) = link.take() else {
                break; // The test permits one synchronous request on this turn.
            };
            let Some(request) = self.door.request() else {
                break; // An unavailable or stopped writer has no request.
            };
            self.send_due = false;
            let reply = server.request(&request);
            if matches!(delivery, Delivery::Arrived) {
                self.door.install(reply.clone()); // Install in queue order and step for its answer.
            }
            exchange = Some(Exchange { request, reply });
        }
        assert_eq!(answers, expected);
        (answers, exchange)
    }

    fn turn(&mut self, op: CollectionOp, expected: CollectionReply) -> CollectionReply {
        self.posted += 1;
        let capability = self.posted;
        assert!(self.pending.insert(capability));
        self.door.post(CollectionWork { capability, op }).unwrap();
        let (mut replies, exchange) =
            self.run(None, false, &[Response::Collection(capability, expected)]);
        assert_eq!(exchange, None);
        let Some(Response::Collection(_, reply)) = replies.pop() else {
            unreachable!()
        };
        reply
    }

    fn edit(&mut self, write: Write, seq: u64) -> OriginHead {
        let op = operation(self.door.epoch(), seq);
        self.turn(edit(op, self.door.head(), vec![write]), committed(op, seq));
        OriginHead {
            seq,
            last_op: Some(op),
        }
    }

    fn read(&mut self, head: OriginHead, rows: &[Presented]) -> Vec<Presented> {
        let reply = self.turn(
            read(Cut::Low, usize::from(LIMITS.rows)),
            CollectionReply::Read(Ok(OriginWindow {
                head,
                rows: rows.to_vec(),
            })),
        );
        let CollectionReply::Read(Ok(window)) = reply else {
            unreachable!()
        };
        window.rows
    }

    fn exchange(
        &mut self,
        server: &mut Server,
        timer: bool,
        expected: Installed<Error>,
    ) -> Exchange {
        self.run(
            Some((server, Delivery::Arrived)),
            timer,
            &[Response::Install(expected)],
        )
        .1
        .expect("the host sent its due request")
    }
}

fn saved(installation: u8, number: u64, intent: Intent, refused: Option<u8>) -> SavedWrite {
    SavedWrite {
        handle: Handle {
            installation: [installation; 16],
            number,
        },
        refused,
        operation: notes::encode_saved(&intent).unwrap().0,
    }
}

fn server_rows(server: &mut Server) -> Vec<Presented> {
    // The reference server has no row accessor. Read its complete view from position zero.
    let observer = [3; 16];
    server.register(observer);
    let empty = Stored::default();
    let (_, certification) =
        ReferenceClient::certify(&empty, true, INCARNATION, observer, LIMITS).unwrap();
    let certified = empty.apply(&certification.unwrap());
    let reply = server.request(&ReferenceClient::request(&certified, LIMITS));
    let batch = ReferenceClient::install(&certified, &reply, LIMITS).unwrap();
    certified.admit(&batch, LIMITS).unwrap();
    certified
        .apply(&batch)
        .confirmed
        .into_iter()
        .map(|(key, row)| {
            let (title, body) = notes::row_parts(&row).unwrap();
            assert_eq!(body, b"");
            presented(
                std::str::from_utf8(&key).unwrap(),
                std::str::from_utf8(title).unwrap(),
            )
        })
        .collect()
}

fn two_doors_share_one_server<D: StoreDirectory>(directory: impl Fn() -> D) {
    use exact_sync_api::Installed::{Installed, NothingNew};

    let root = root();
    let paths = [root.path().join("a"), root.path().join("b")];
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let config_a = partition(&descriptor, 1);
    let config_b = partition(&descriptor, 2);
    let mut a = Host::launch(directory(), &paths[0], config_a);
    let mut b = Host::launch(directory(), &paths[1], config_b);
    let zero = OriginHead::default();
    let mut server = server();
    server.register(config_b.installation);

    a.turn(open(), CollectionReply::Opened(Ok(zero)));
    b.turn(open(), CollectionReply::Opened(Ok(zero)));
    let a1 = a.edit(Write::Add(row("k1", "first")), 1);
    let first = [presented("k1", "first")];
    a.read(a1, &first);
    b.read(zero, &[]);
    let pending_a1 = saved(
        1,
        1,
        Intent::Add {
            key: b"k1".to_vec(),
            title: b"first".to_vec(),
        },
        None,
    );
    assert_eq!(a.door.writes(), Some(vec![pending_a1]));
    assert_eq!(b.door.writes(), Some(vec![]));

    a.exchange(&mut server, false, Installed);
    b.exchange(&mut server, true, Installed);
    a.read(a1, &first);
    b.read(zero, &first);
    assert_eq!(a.door.writes(), Some(vec![]));
    assert_eq!(b.door.writes(), Some(vec![]));

    let b1 = b.edit(Write::Put(row("k1", "changed")), 1);
    b.exchange(&mut server, false, Installed);
    a.exchange(&mut server, true, Installed);
    let changed = presented("k1", "changed");
    a.read(a1, std::slice::from_ref(&changed));
    b.read(b1, std::slice::from_ref(&changed));
    assert_eq!(a.door.writes(), Some(vec![]));
    assert_eq!(b.door.writes(), Some(vec![]));

    let a2 = a.edit(Write::Add(row("k2", "from A")), 2);
    let b2 = b.edit(Write::Add(row("k2", "from B")), 2);
    let shared = [changed.clone(), presented("k2", "from A")];
    a.read(a2, &shared);
    b.read(b2, &[changed, presented("k2", "from B")]);
    let pending_b2 = saved(
        2,
        2,
        Intent::Add {
            key: b"k2".to_vec(),
            title: b"from B".to_vec(),
        },
        None,
    );
    assert_eq!(
        a.door.writes(),
        Some(vec![saved(
            1,
            2,
            Intent::Add {
                key: b"k2".to_vec(),
                title: b"from A".to_vec(),
            },
            None,
        )])
    );
    assert_eq!(
        b.door.writes().as_deref(),
        Some(std::slice::from_ref(&pending_b2))
    );
    a.exchange(&mut server, false, Installed);
    b.exchange(&mut server, false, Installed);
    a.exchange(&mut server, true, Installed);
    a.exchange(&mut server, true, NothingNew);
    b.exchange(&mut server, true, NothingNew);
    assert_eq!((a.door.waiting(), b.door.waiting()), (Some(0), Some(0)));
    a.read(a2, &shared);
    b.read(b2, &shared);
    let kept = SavedWrite {
        refused: Some(3),
        ..pending_b2
    };
    assert_eq!(a.door.writes(), Some(vec![]));
    assert_eq!(b.door.writes(), Some(vec![kept.clone()]));
    b.door.dismiss(kept.handle);
    assert_eq!(
        b.run(None, false, &[Response::Dismiss(Dismissed::Dismissed)])
            .1,
        None
    );
    assert_eq!(b.door.writes(), Some(vec![]));
    a.read(a2, &shared);
    b.read(b2, &shared);

    let a3 = a.edit(Write::Remove(position("k1").key), 3);
    a.exchange(&mut server, false, Installed);
    b.exchange(&mut server, true, Installed);
    a.read(a3, &shared[1..]);
    b.read(b2, &shared[1..]);
    assert_eq!(a.door.writes(), Some(vec![]));
    assert_eq!(b.door.writes(), Some(vec![]));

    let a4 = a.edit(Write::Put(row("k2", "after loss")), 4);
    let lost = a
        .run(Some((&mut server, Delivery::Lost)), false, &[])
        .1
        .unwrap();
    let final_rows = [presented("k2", "after loss")];
    a.read(a4, &final_rows);
    b.read(b2, &shared[1..]);
    let pending_a4 = saved(
        1,
        4,
        Intent::Replace {
            key: b"k2".to_vec(),
            title: b"after loss".to_vec(),
        },
        None,
    );
    assert_eq!(a.door.writes(), Some(vec![pending_a4]));
    let retry = a.exchange(&mut server, true, Installed);
    assert_eq!(
        retry, lost,
        "the next request and its complete reply match the lost exchange"
    );
    b.exchange(&mut server, true, Installed);
    a.read(a4, &final_rows);
    b.read(b2, &final_rows);
    assert_eq!(a.door.writes(), Some(vec![]));
    assert_eq!(b.door.writes(), Some(vec![]));

    let before_replay = (a.door.revision(), a.door.request());
    a.door.install(retry.reply);
    assert_eq!(a.run(None, false, &[Response::Install(NothingNew)]).1, None);
    assert_eq!((a.door.revision(), a.door.request()), before_replay);
    assert_eq!(a.door.writes(), Some(vec![]));
    a.read(a4, &final_rows);

    let mut a = a.relaunch(directory(), &paths[0], partition(&descriptor, 4));
    let mut b = b.relaunch(directory(), &paths[1], partition(&descriptor, 5));
    a.turn(open(), CollectionReply::Opened(Ok(zero)));
    b.turn(open(), CollectionReply::Opened(Ok(zero)));
    let a_rows = a.read(zero, &final_rows);
    let b_rows = b.read(zero, &final_rows);
    assert!(a.pending.is_empty() && b.pending.is_empty());
    assert_eq!(a.door.writes(), Some(vec![]));
    assert_eq!(b.door.writes(), Some(vec![]));
    assert_eq!(a_rows, b_rows);
    assert_eq!(server_rows(&mut server), a_rows);
}

mod cases {
    use super::*;

    directory_cases![two_doors_share_one_server];
}
