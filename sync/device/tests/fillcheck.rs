//! Batch charges for version 1 Notes exchanges (LLP 1203.000 §5.1).

#[allow(dead_code)]
mod support;

use std::{cell::RefCell, ops::Range as RowRange, rc::Rc};

use exact_store_api::{
    Batch, Durability, Range, Refusal, Space, Store, Value, ENTRY_HEADER_BYTES, MAX_BATCH_BYTES,
};
use exact_store_memory::{Directories, Memory};
use exact_sync_api::{Availability, Installed, Intent, Limits, Session, ViewRow, Written};
use exact_sync_client::{notes, wire::KEY_BYTES, ReferenceClient};
use exact_sync_device::DevicePort;
use exact_sync_reference::{Limits as ReferenceLimits, Server};
use exact_sync_search::wire::{self, Request, Response, Verdict};
use support::{memory, CollectionOn, Device, BINDING, INCARNATION, INSTALLATION};

const V1: ReferenceLimits = ReferenceLimits::V1;
const LIMITS: Limits = Limits {
    run: V1.run,
    kept: V1.kept,
    rows: V1.rows,
    gone: V1.gone,
    pending: support::LIMITS.pending,
};
const WRITER: [u8; 16] = [3; 16];
const TITLE_BYTES: usize = 64;
const BODY_BYTES: usize = 256;
const ACTION_TEXT_BYTES: usize = 4096;
const MAX_OPERATION_BYTES: usize = 4229;
// One bulk apply may be capped here (LLP 1172.026.005 §6).
const BULK_APPLY_BYTES: usize = 1_048_576;

struct Observed {
    store: Memory,
    charges: Rc<RefCell<Vec<usize>>>,
}

impl Store for Observed {
    fn opened_durable(&self) -> bool {
        self.store.opened_durable()
    }

    fn get(&self, key: &[u8]) -> Result<Option<Value>, Refusal> {
        self.store.get(key)
    }

    fn get_many(&self, keys: &[&[u8]]) -> Result<Vec<Option<Value>>, Refusal> {
        self.store.get_many(keys)
    }

    fn range(
        &self,
        range: Range<'_>,
        visit: &mut dyn FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<(), Refusal> {
        self.store.range(range, visit)
    }

    fn commit(&mut self, batch: &Batch, durability: Durability) -> Result<(), Refusal> {
        // Batch::new uses this charge but exposes only the coalesced entries.
        let charge = batch
            .entries()
            .map(|(key, value)| ENTRY_HEADER_BYTES + key.len() + value.map_or(0, <[u8]>::len))
            .sum();
        self.charges.borrow_mut().push(charge);
        self.store.commit(batch, durability)
    }

    fn maintain(&mut self) -> Result<bool, Refusal> {
        self.store.maintain()
    }

    fn space(&self) -> Result<Space, Refusal> {
        self.store.space()
    }
}

struct Exchange {
    server: Server,
    writer: Request,
    device: Session<ReferenceClient, Device<Observed>>,
    charges: Rc<RefCell<Vec<usize>>>,
}

impl Exchange {
    fn new() -> Self {
        let mut server = support::server();
        server.register(WRITER);
        let writer = Request {
            incarnation: INCARNATION,
            installation: WRITER,
            base: 0,
            acknowledged: 0,
            first: 1,
            chain: wire::chain0(&WRITER, INCARNATION),
            ops: Vec::new(),
        };
        let charges = Rc::new(RefCell::new(Vec::new()));
        let store = Observed {
            store: memory(&Directories::default(), 1),
            charges: Rc::clone(&charges),
        };
        let port = DevicePort::new(CollectionOn::new(store), BINDING, LIMITS);
        let mut device = Session::open(port, INCARNATION, INSTALLATION, LIMITS);
        assert_eq!(device.certify(), Availability::Ready);
        Self {
            server,
            writer,
            device,
            charges,
        }
    }

    fn write(&mut self, tag: u8, key: &[u8], text: Option<&[u8]>) {
        let operation = notes::operation(tag, key, text).unwrap();
        self.writer.chain = wire::chain_next(&self.writer.chain, &operation);
        self.writer.ops.push(operation);
        if self.writer.ops.len() == usize::from(V1.run) {
            self.send();
        }
    }

    fn send(&mut self) {
        if self.writer.ops.is_empty() {
            return;
        }
        let bytes = self.server.request(&wire::encode_request(&self.writer));
        let reply = response(&bytes);
        assert_eq!(
            reply.frontier,
            self.writer.first + self.writer.ops.len() as u64 - 1
        );
        assert_eq!(reply.outcomes.len(), self.writer.ops.len());
        assert!(reply.outcomes.iter().all(|&(_, v)| v == Verdict::Accepted));
        self.writer.base = reply.position;
        self.writer.acknowledged = reply.frontier;
        self.writer.first = reply.frontier + 1;
        self.writer.ops.clear();
    }

    fn add_row(&mut self, key: &[u8], title: &[u8], body: &[u8]) {
        self.write(0, key, Some(title));
        if !body.is_empty() {
            self.write(3, key, Some(body));
        }
    }

    fn fill(&mut self, indices: RowRange<usize>) {
        for index in indices {
            self.add_row(
                &largest_key(index),
                &[b't'; TITLE_BYTES],
                &[b'b'; BODY_BYTES],
            );
        }
    }

    fn save_maximal_appends(&mut self) {
        let intent = Intent::Append {
            key: largest_key(0),
            text: vec![b'x'; ACTION_TEXT_BYTES],
        };
        for _ in 0..LIMITS.pending {
            let saved = self.device.write(&intent, &[]);
            assert!(matches!(saved, Written::Saved { .. }), "{saved:?}");
        }
        let pending = self.device.writes().unwrap();
        assert_eq!(pending.len(), 64);
        assert!(pending
            .iter()
            .all(|write| write.refused.is_none() && write.operation.len() == MAX_OPERATION_BYTES));
    }

    fn install(&mut self, kind: u8, images: usize, refusal: Option<u8>) -> (usize, Response) {
        self.send();
        let bytes = self.server.request(&self.device.request().unwrap());
        let reply = response(&bytes);
        assert_eq!(reply.kind, kind);
        assert_eq!(reply.images.len(), images);
        if let Some(reason) = refusal {
            assert_eq!(reply.outcomes.len(), 64);
            assert!(reply
                .outcomes
                .iter()
                .all(|&(_, v)| v == Verdict::Refused(reason)));
        } else {
            assert!(reply.outcomes.is_empty());
        }

        self.charges.borrow_mut().clear();
        assert_eq!(self.device.install(&bytes), Installed::Installed);
        let charges = self.charges.borrow();
        assert_eq!(charges.len(), 1, "commits for a single reply: {charges:?}");
        (charges[0], reply)
    }
}

fn response(bytes: &[u8]) -> Response {
    let wire::Reply::Response(reply) = wire::decode_reply(bytes, V1.rows, V1.kept) else {
        panic!("expected a server response");
    };
    reply
}

fn largest_key(index: usize) -> Vec<u8> {
    let mut key = vec![0; KEY_BYTES];
    // The all-zero key is unique. Each other key has one nonzero ASCII byte.
    if let Some(index) = index.checked_sub(1) {
        key[KEY_BYTES - 1 - index / 127] = (index % 127 + 1) as u8;
    }
    key
}

fn assert_rows(exchange: &Exchange, reply: Response) {
    let expected: Vec<_> = reply
        .images
        .into_iter()
        .map(|(key, row)| ViewRow {
            key,
            row: row.expect("a full row"),
            pending: false,
        })
        .collect();
    assert_eq!(exchange.device.window().unwrap(), expected);
}

#[test]
fn worst_whole_reply_fits_one_batch() {
    let rows = usize::from(V1.rows);
    let mut exchange = Exchange::new();
    exchange.fill(0..rows);
    let (_, initial) = exchange.install(wire::CHANGES, rows, None);
    assert_rows(&exchange, initial);
    exchange.save_maximal_appends();
    for index in 0..rows {
        exchange.write(2, &largest_key(index), None);
    }
    exchange.fill(rows..2 * rows);
    // At ROWS 256 the owed keys exceed ROWS. Above GONE the base precedes the floor.
    let (charge, reply) = exchange.install(wire::WHOLE, rows, Some(2));
    for (label, limit) in [
        ("store batch", MAX_BATCH_BYTES),
        ("bulk apply", BULK_APPLY_BYTES),
    ] {
        let margin = limit as isize - charge as isize;
        assert!(
            charge < limit,
            "{label}: {charge} bytes, limit {limit}, margin {margin} bytes"
        );
    }
    assert_eq!(charge, 923_481, "whole reply charge");
    assert_rows(&exchange, reply);
}

#[test]
fn worst_changes_reply_fits_one_batch() {
    let rows = usize::from(V1.rows);
    let mut exchange = Exchange::new();
    exchange.fill(0..rows);
    exchange.save_maximal_appends();
    let (charge, _) = exchange.install(wire::CHANGES, rows, Some(6));
    assert_eq!(charge, 715_935, "changes reply charge");
}

#[test]
fn first_fill_fits_one_batch() {
    let rows = usize::from(V1.rows);
    let mut exchange = Exchange::new();
    exchange.fill(0..rows);
    let (charge, _) = exchange.install(wire::CHANGES, rows, None);
    assert_eq!(charge, 441_055, "first fill charge");
}

// store/collection/src/storage.rs writes a primary key (9 + K + Z), an order key
// (25 + 2K + 2Z) with an empty value, and the primary value (79 + 4K + T + B).
// The value includes its version, generation and stamp, plus Row (31 + K + T + B),
// Identity (13 + K) and Position (18 + 2K) from store/collection-api/src/records.rs.
// Inserting or deleting a row writes both entries with six-byte headers. Deletes carry no values.
const fn row_charges(k: usize, z: usize, t: usize, b: usize) -> (usize, usize) {
    (125 + 7 * k + 3 * z + t + b, 46 + 3 * k + 3 * z)
}

#[test]
fn row_charge_matches_layout() {
    let mut control = Exchange::new();
    control.write(2, b"absent", None);
    let (empty_fill, _) = control.install(wire::CHANGES, 0, None);

    for (k, z, t, b) in [
        (1, 0, 0, 0),
        (1, 1, 0, 0),
        (37, 0, 24, 120),
        (19, 7, 11, 23),
        (KEY_BYTES, KEY_BYTES - 1, TITLE_BYTES, BODY_BYTES),
        (KEY_BYTES, KEY_BYTES, TITLE_BYTES, BODY_BYTES),
    ] {
        let mut exchange = Exchange::new();
        let mut key = vec![b'k'; k];
        key[..z].fill(0);
        let (put, remove) = row_charges(k, z, t, b);
        exchange.add_row(&key, &vec![b't'; t], &vec![b'b'; b]);
        let (charge, _) = exchange.install(wire::CHANGES, 1, None);
        assert_eq!(
            charge,
            empty_fill + put,
            "row put (K, Z, T, B) = ({k}, {z}, {t}, {b})"
        );

        // Removing an absent key advances position without changing any row.
        exchange.write(2, b"absent", None);
        let (empty_advance, _) = exchange.install(wire::CHANGES, 0, None);
        exchange.write(2, &key, None);
        let (charge, _) = exchange.install(wire::CHANGES, 1, None);
        assert_eq!(
            charge,
            empty_advance + remove,
            "row removal (K, Z, T, B) = ({k}, {z}, {t}, {b})"
        );
    }
}

#[test]
fn batch_bounds_cover_version_one_rows() {
    let (put, remove) = row_charges(KEY_BYTES, KEY_BYTES - 1, TITLE_BYTES, BODY_BYTES);
    // One all-zero key adds three bytes. An advancing whole reply pays 150 bytes
    // for metadata and 66 bytes plus the operation per newly kept refusal.
    let fixed = 150 + 3 + usize::from(LIMITS.pending) * (66 + MAX_OPERATION_BYTES);
    let largest = |limit| (limit - 1 - fixed) / (put + remove);
    let store_rows = largest(MAX_BATCH_BYTES);
    let bulk_rows = largest(BULK_APPLY_BYTES);
    assert_eq!(store_rows, 1547);
    assert_eq!(bulk_rows, 305);
    let rows = usize::from(V1.rows);
    assert!(
        rows <= store_rows,
        "ROWS {rows} exceeds store bound {store_rows}"
    );
    assert!(
        rows <= bulk_rows,
        "ROWS {rows} exceeds bulk apply bound {bulk_rows}"
    );
}
