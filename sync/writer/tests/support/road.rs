use std::{collections::BTreeMap, path::PathBuf};

use exact_collection::Engine;
use exact_collection_api::Value;
use exact_store_api::StoreDirectory;
use exact_store_sqlite::SqliteDirectory;
use exact_sync_api::{
    Availability, Dismissed, Edit, Edited, Handle, Installed, Intent, Poll, Stopped, ViewRow,
    Write, Written,
};
use exact_sync_client::notes;
use exact_sync_reference::{Limits, Server};
use exact_sync_writer::{Reply, Work, Writer};

use super::{native, partition, root, step, BINDING, CATALOG, INCARNATION};

#[derive(Default)]
struct Saved {
    rows: BTreeMap<Vec<u8>, (Vec<u8>, bool)>,
    writes: Vec<Write>,
    drafts: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl Saved {
    fn window(&self) -> Vec<ViewRow> {
        self.rows
            .iter()
            .map(|(key, (row, pending))| ViewRow {
                key: key.clone(),
                row: row.clone(),
                pending: *pending,
            })
            .collect()
    }

    fn check<D: StoreDirectory>(&self, writer: &Writer<'_, D, usize>) {
        assert_eq!(writer.window(), Some(self.window()));
        assert_eq!(writer.writes().as_ref(), Some(&self.writes));
        let waiting = self
            .writes
            .iter()
            .filter(|write| write.refused.is_none())
            .count();
        assert_eq!(writer.waiting(), Some(waiting as u64));
        assert_eq!(writer.stopped(), Stopped::No);
        assert!(writer.held().is_none());
        for write in &self.writes {
            let expected = write.refused.map_or(Poll::Pending, Poll::Refused);
            assert_eq!(writer.poll(write.handle), Some(Ok(expected)));
        }
    }

    fn edit(&mut self, edit: &Edit) {
        match &edit.value {
            Some(value) => self.drafts.insert(edit.key.clone(), value.clone()),
            None => self.drafts.remove(&edit.key),
        };
    }
}

struct Road<D: StoreDirectory, F> {
    directory: F,
    paths: [PathBuf; 2],
    writers: [Option<Writer<'static, D, usize>>; 2],
    saved: [Saved; 2],
    turn: usize,
    stop_at: Option<usize>,
    all_stops: bool,
    server: Server,
}

impl<D: StoreDirectory, F: Fn() -> D> Road<D, F> {
    fn writer(&mut self, device: usize) -> &mut Writer<'static, D, usize> {
        self.writers[device].as_mut().unwrap()
    }

    fn call(&mut self, device: usize, work: Work) -> Reply {
        self.turn += 1;
        let turn = self.turn;
        let writer = self.writer(device);
        let revision = writer.revision();
        let answer = step(writer, turn, work);
        assert!(writer.revision() >= revision);
        answer
    }

    fn checkpoint(&mut self, device: usize) {
        self.saved[device].check(self.writers[device].as_ref().unwrap());
        if self.stop_at == Some(self.turn) || self.all_stops {
            let epoch = self.writer(device).epoch();
            drop(self.writers[device].take());
            let mut writer = Writer::launch(
                (self.directory)(),
                &self.paths[device],
                partition(3 + self.turn as u8),
            )
            .unwrap();
            assert_eq!(writer.epoch(), epoch + 1);
            assert_eq!(writer.availability(), Availability::Opened);
            assert_eq!(
                writer.window(),
                Some(self.saved[device].window()),
                "window before certification at stop {}",
                self.turn
            );
            assert_eq!(writer.writes(), None);
            assert_eq!(writer.request(), None);
            assert!(matches!(
                step(&mut writer, self.turn, Work::Certify),
                Reply::Certified(Availability::Ready)
            ));
            self.saved[device].check(&writer);
            self.writers[device] = Some(writer);
        }
    }

    fn certify(&mut self, device: usize) {
        assert!(matches!(
            self.call(device, Work::Certify),
            Reply::Certified(Availability::Ready)
        ));
        self.checkpoint(device);
    }

    fn write(&mut self, device: usize, intent: Intent, edit: Edit, number: u64) -> Vec<u8> {
        let installation = [device as u8 + 1; 16];
        let handle = Handle {
            installation,
            number,
        };
        let (operation, key) = notes::encode_saved(&intent).unwrap();
        let answer = self.call(
            device,
            Work::Write {
                intent,
                edits: vec![edit.clone()],
            },
        );
        assert!(
            matches!(answer, Reply::Written(Written::Saved { handle: got, key: ref issued }) if got == handle && *issued == key),
            "{answer:?}"
        );
        self.saved[device].writes.push(Write {
            handle,
            refused: None,
            operation,
        });
        self.saved[device].edit(&edit);
        key.unwrap_or_default()
    }

    fn exchange(&mut self, device: usize) {
        let request = self.writer(device).request().expect("certified request");
        let reply = self.server.request(&request);
        let answer = self.call(device, Work::Install(reply));
        assert!(
            matches!(answer, Reply::Installed(Installed::Installed)),
            "{answer:?}"
        );
    }

    fn check_drafts(&mut self) {
        for device in 0..2 {
            let epoch = self.writer(device).epoch();
            drop(self.writers[device].take());
            let handle = (self.directory)().open(&self.paths[device], epoch).unwrap();
            let engine = Engine::new_with_local_collections(&CATALOG, handle).unwrap();
            for key in [
                b"draft".as_slice(),
                b"body",
                b"refusal",
                b"archive",
                b"scratch",
            ] {
                let row = engine
                    .lookup(BINDING.drafts.collection, &[Value::Bytes(key.to_vec())])
                    .unwrap();
                let fields = self.saved[device]
                    .drafts
                    .get(key)
                    .map(|value| vec![Value::Bytes(key.to_vec()), Value::Bytes(value.clone())]);
                assert_eq!(
                    row.map(|row| row.fields),
                    fields,
                    "device {device} draft {key:?}"
                );
            }
        }
    }
}

fn draft(key: &[u8], value: &[u8]) -> Edit {
    Edit {
        key: key.to_vec(),
        value: Some(value.to_vec()),
    }
}

pub fn add(title: &[u8]) -> Intent {
    Intent::Add {
        key: String::from_utf8_lossy(title).as_bytes().to_vec(),
        title: title.to_vec(),
    }
}

const STEPS: usize = 12;

fn drive<D: StoreDirectory>(directory: impl Fn() -> D, stop_at: Option<usize>, all_stops: bool) {
    let root = root();
    let paths = ["notes-a", "notes-b"].map(|name| root.path().join(name));
    let writers = std::array::from_fn(|device| {
        let writer =
            Writer::launch(directory(), &paths[device], partition(device as u8 + 1)).unwrap();
        assert_eq!(writer.availability(), Availability::Opened);
        assert_eq!(writer.window(), Some(vec![]));
        assert!(writer.request().is_none());
        Some(writer)
    });
    let mut server = Server::start(INCARNATION, Limits::V1, 0);
    server.register([1; 16]);
    server.register([2; 16]);
    let mut road = Road {
        directory,
        paths,
        writers,
        saved: Default::default(),
        turn: 0,
        stop_at,
        all_stops,
        server,
    };

    road.certify(0);
    road.certify(1);
    let alpha = road.write(0, add(b"alpha"), draft(b"draft", b"alpha"), 1);
    road.saved[0]
        .rows
        .insert(alpha.clone(), (notes::row(b"alpha", b""), true));
    road.checkpoint(0);
    road.write(
        0,
        Intent::Append {
            key: alpha.clone(),
            text: b"body".to_vec(),
        },
        draft(b"body", b"body"),
        2,
    );
    let alpha_row = notes::row(b"alpha", b"body");
    road.saved[0]
        .rows
        .insert(alpha.clone(), (alpha_row.clone(), true));
    road.checkpoint(0);
    let long_title = [b'x'; 65];
    road.write(0, add(&long_title), draft(b"refusal", &long_title), 3);
    road.checkpoint(0);
    let beta = road.write(1, add(b"beta"), draft(b"draft", b"beta"), 1);
    let beta_row = notes::row(b"beta", b"");
    road.saved[1]
        .rows
        .insert(beta.clone(), (beta_row.clone(), true));
    road.checkpoint(1);

    road.exchange(0);
    road.saved[0]
        .rows
        .insert(alpha.clone(), (alpha_row.clone(), false));
    let mut refusal = road.saved[0].writes.pop().unwrap();
    refusal.refused = Some(1);
    road.saved[0].writes = vec![refusal.clone()];
    road.checkpoint(0);

    road.exchange(1);
    road.saved[1]
        .rows
        .insert(alpha.clone(), (alpha_row.clone(), false));
    road.saved[1]
        .rows
        .insert(beta.clone(), (beta_row.clone(), false));
    road.saved[1].writes.clear();
    road.checkpoint(1);

    let archive = draft(b"archive", &long_title);
    let remove = Edit {
        key: b"refusal".to_vec(),
        value: None,
    };
    assert!(matches!(
        road.call(
            0,
            Work::Dismiss {
                handle: refusal.handle,
                edits: vec![archive.clone(), remove.clone()]
            }
        ),
        Reply::Dismissed(Dismissed::Dismissed)
    ));
    road.saved[0].writes.clear();
    road.saved[0].edit(&archive);
    road.saved[0].edit(&remove);
    assert_eq!(road.writer(0).poll(refusal.handle), Some(Ok(Poll::Settled)));
    road.checkpoint(0);

    road.exchange(0);
    road.saved[0]
        .rows
        .insert(beta.clone(), (beta_row.clone(), false));
    road.checkpoint(0);
    let scratch = draft(b"scratch", b"local");
    assert!(matches!(
        road.call(1, Work::Edit(vec![scratch.clone()])),
        Reply::Edited(Edited::Edited)
    ));
    road.saved[1].edit(&scratch);
    road.checkpoint(1);
    assert!(matches!(
        road.call(0, Work::Install(vec![0xff])),
        Reply::Installed(Installed::NotAReply)
    ));
    road.checkpoint(0);

    let mut rows = vec![
        ViewRow {
            key: alpha,
            row: alpha_row,
            pending: false,
        },
        ViewRow {
            key: beta,
            row: beta_row,
            pending: false,
        },
    ];
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    let expected = Some(rows);
    assert_eq!(road.turn, STEPS);
    for device in 0..2 {
        assert_eq!(road.writer(device).window(), expected.clone());
    }
    road.check_drafts();
}

#[test]
fn native_two_device_road() {
    drive(native, None, false);
}

#[test]
fn sqlite_two_device_road() {
    drive(|| SqliteDirectory, None, false);
}

#[test]
fn native_road_restarts_at_sampled_steps_3() {
    drive(native, Some(3), false);
}

#[test]
fn native_road_restarts_at_sampled_steps_7() {
    drive(native, Some(7), false);
}

#[test]
fn native_road_restarts_at_sampled_steps_11() {
    drive(native, Some(11), false);
}

#[test]
#[ignore = "hourly native road stops"]
fn hourly_native_road_restarts_at_every_step() {
    for stop in 1..=STEPS {
        drive(native, Some(stop), false);
    }
    drive(native, None, true);
}
