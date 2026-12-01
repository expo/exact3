#![cfg(unix)]

macro_rules! directory_cases {
    ($($case:ident),+ $(,)?) => {
        $(
            #[test]
            fn $case() {
                super::$case(native);
                super::$case(|| SqliteDirectory);
            }
        )+
    };
}

#[path = "support/active.rs"]
mod active;
#[path = "support/dismiss.rs"]
mod dismiss;
#[path = "support/store.rs"]
mod observed;
#[path = "support/parity.rs"]
mod parity;
#[path = "support/recovery.rs"]
mod recovery;
#[path = "support/road.rs"]
mod road;

use exact_collection_api::origin::StoreWhy;
use exact_collection_api::{
    Collection, Cut, Descriptor, Field, Holding, Identity, Invalid, Located, Position, Presented,
    Projection, Row, Scalar, Source, Value,
};
use exact_collection_door::{
    collection_id, CollectionOp, CollectionReply, CollectionWork, Edit, EditDelivery, EditReply,
    OperationId, OriginHead, OriginRefusal, OriginWindow, Write,
};
use exact_store_api::{Durability, Epoch, Refusal as StoreRefusal, StoreDirectory};
use exact_store_file_host::NativeDirectory;
use exact_store_sqlite::SqliteDirectory;
use exact_sync_api::{
    Availability, Core, Failure, Installed, Intent, Limits, Poll, Stopped, Stored, Written,
};
use exact_sync_client::{notes, ReferenceClient};
use exact_sync_device::{Binding, Error, Table};
use exact_sync_door::{AppCollection, Door, Stepped};
use exact_sync_reference::{Limits as ServerLimits, Server};
use exact_sync_writer::{Partition, Posted, Refused, Reply, Work, Writer};
use observed::{Call, Observed};
use std::{path::Path, rc::Rc};

const APP: &str = "dev.exact.notes";
const NAME: &str = "notes";
const APP_COLLECTION: AppCollection<'static> = AppCollection {
    app_id: APP,
    name: NAME,
    shape: 7,
    version: 9,
};
const INCARNATION: u64 = 1;
const LIMITS: Limits = Limits {
    run: 64,
    kept: 192,
    rows: 256,
    gone: 256,
    pending: 64,
};
const KEY_ORDER: &[Projection] = &[Projection {
    field: 1,
    descending: false,
}];
const NOTE_FIELDS: &[Field] = &[
    field(1, Scalar::Text),
    field(2, Scalar::Text),
    field(3, Scalar::Text),
];
const DRAFT_FIELDS: &[Field] = &[field(1, Scalar::Bytes), field(2, Scalar::Bytes)];

const fn field(number: u32, scalar: Scalar) -> Field {
    Field {
        number,
        scalar,
        nullable: false,
        apart: None,
    }
}

struct Catalog {
    collections: [Collection<'static>; 2],
    ids: [u32; 1],
}

impl Catalog {
    fn notes() -> Self {
        let id = collection_id(APP, NAME).unwrap();
        Self {
            collections: [
                Collection {
                    id,
                    holding: Holding::Resident,
                    shape: 1,
                    version: 1,
                    fields: NOTE_FIELDS,
                    primary: &[1],
                    order: KEY_ORDER,
                    prefix_len: 0,
                },
                Collection {
                    id: 2,
                    holding: Holding::Resident,
                    shape: 2,
                    version: 1,
                    fields: DRAFT_FIELDS,
                    primary: &[1],
                    order: &[],
                    prefix_len: 0,
                },
            ],
            ids: [id],
        }
    }

    fn source(&self) -> [Source<'_>; 1] {
        [Source {
            id: 3,
            collections: &self.ids,
        }]
    }

    fn descriptor<'a>(&'a self, sources: &'a [Source<'a>]) -> Descriptor<'a> {
        Descriptor {
            sources,
            collections: &self.collections,
        }
    }
}

fn partition<'a>(catalog: &'a Descriptor<'a>, candidate: u8) -> Partition<'a> {
    Partition {
        catalog,
        binding: Binding {
            source: 3,
            notes: table(&catalog.collections[0]),
            drafts: table(&catalog.collections[1]),
        },
        incarnation: INCARNATION,
        installation: [candidate; 16],
        limits: LIMITS,
    }
}

fn table(collection: &Collection<'_>) -> Table {
    Table {
        collection: collection.id,
        shape: collection.shape,
        version: collection.version,
    }
}

fn root() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn native() -> NativeDirectory {
    NativeDirectory::new(7, Default::default())
}

fn open() -> CollectionOp {
    CollectionOp::Open {
        app_id: APP.into(),
        name: NAME.into(),
    }
}

fn read(from: Cut, limit: usize) -> CollectionOp {
    CollectionOp::Read { from, limit }
}

fn row(key: &str, title: &str) -> Row {
    Row {
        shape: APP_COLLECTION.shape,
        version: APP_COLLECTION.version,
        fields: vec![Value::Text(key.into()), Value::Text(title.into())],
    }
}

fn operation(epoch: Epoch, counter: u64) -> OperationId {
    OperationId { epoch, counter }
}

fn edit(op: OperationId, expected_head: OriginHead, writes: Vec<Write>) -> CollectionOp {
    CollectionOp::Edit(Edit {
        collection: collection_id(APP, NAME).unwrap(),
        op,
        expected_head,
        writes,
    })
}

fn turn<D: StoreDirectory>(
    door: &mut Door<'_, D, usize>,
    capability: usize,
    op: CollectionOp,
) -> CollectionReply {
    door.post(CollectionWork { capability, op }).unwrap();
    answered(door.step(), capability)
}

fn answered<C: std::fmt::Debug + PartialEq>(
    result: Option<Stepped<C>>,
    wanted: C,
) -> CollectionReply {
    let Some(Stepped::Collection { capability, reply }) = result else {
        panic!("expected collection answer {wanted:?}, got {result:?}");
    };
    assert_eq!(capability, wanted);
    reply
}

fn opened<D: StoreDirectory>(door: &mut Door<'_, D, usize>) {
    assert_eq!(
        turn(door, 0, open()),
        CollectionReply::Opened(Ok(door.head()))
    );
}

fn committed(op: OperationId, seq: u64) -> CollectionReply {
    CollectionReply::Edited(EditDelivery::Answer(EditReply::Committed {
        op,
        head: OriginHead {
            seq,
            last_op: Some(op),
        },
    }))
}

fn saved_means_strict<D: StoreDirectory>(directory: impl Fn() -> D, path: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let observed = Rc::new(Observed::default());
    let mut door = Door::launch(
        observed.directory(directory()),
        path,
        partition(&descriptor, 1),
        APP_COLLECTION,
    )
    .expect("the Notes door launches");
    opened(&mut door);
    observed.take_calls();

    let op = operation(door.epoch(), 1);
    let add = edit(op, door.head(), vec![Write::Add(row("a", " x "))]);
    assert_eq!(turn(&mut door, 1, add), committed(op, 1));
    assert_eq!(
        observed.take_calls(),
        [Call::Get, Call::Commit(Durability::Strict)]
    );
    assert_eq!(
        read_rows(&mut door, Cut::Low, 10),
        [presented("a", " x ")],
        "the title keeps its surrounding spaces"
    );
    drop(door);

    let mut door =
        Door::launch(directory(), path, partition(&descriptor, 2), APP_COLLECTION).unwrap();
    opened(&mut door);
    let CollectionReply::Read(Ok(window)) = turn(&mut door, 2, read(Cut::Low, 10)) else {
        panic!("the relaunched door reads its saved rows");
    };
    assert_eq!(window.rows.len(), 1);
    assert_eq!(window.rows[0].row, row("a", " x "));
}

#[test]
fn committed_is_strict_and_survives_relaunch() {
    let root = root();
    saved_means_strict(native, &root.path().join("native"));
    saved_means_strict(|| SqliteDirectory, &root.path().join("sqlite"));
}

fn refused(op: OperationId, why: OriginRefusal) -> CollectionReply {
    CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { op, why }))
}

fn add<D: StoreDirectory>(door: &mut Door<'_, D, usize>, key: &str, title: &str) {
    let head = door.head();
    let op = operation(door.epoch(), head.seq + 1);
    assert_eq!(
        turn(door, 1, edit(op, head, vec![Write::Add(row(key, title))])),
        committed(op, head.seq + 1)
    );
}

fn read_rows<D: StoreDirectory>(
    door: &mut Door<'_, D, usize>,
    from: Cut,
    limit: usize,
) -> Vec<Presented> {
    let CollectionReply::Read(Ok(window)) = turn(door, 2, read(from, limit)) else {
        panic!("a ready door reads its view");
    };
    assert_eq!(window.head, door.head());
    window.rows
}

fn position(key: &str) -> Position {
    let key = vec![Value::Text(key.into())];
    Position {
        order: key.clone(),
        key,
    }
}

fn presented(key: &str, title: &str) -> Presented {
    let position = position(key);
    Presented {
        at: Located {
            identity: Identity {
                collection: collection_id(APP, NAME).unwrap(),
                key: position.key.clone(),
            },
            position,
        },
        row: row(key, title),
    }
}

fn queue<D: StoreDirectory>(door: &mut Door<'_, D, usize>, capability: usize, op: CollectionOp) {
    door.post(CollectionWork { capability, op }).unwrap();
}

fn server() -> Server {
    let mut server = Server::start(INCARNATION, ServerLimits::V1, 0);
    server.register([1; 16]);
    server
}

fn remote_add(server: &mut Server, key: &str, title: &str) {
    server.other(&notes::operation(0, key.as_bytes(), Some(title.as_bytes())).unwrap());
}

fn installed<C: std::fmt::Debug>(answer: Option<Stepped<C>>, expected: Installed<Error>) {
    let Some(Stepped::Installed(actual)) = answer else {
        panic!("expected install answer, got {answer:?}");
    };
    assert_eq!(actual, expected);
}

fn addresses_collection(directory: impl StoreDirectory, path: &Path) {
    let observed = Rc::new(Observed::default());
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door = Door::launch(
        observed.directory(directory),
        path,
        partition(&descriptor, 1),
        APP_COLLECTION,
    )
    .unwrap();
    observed.take_calls();
    let zero = OriginHead::default();
    let op = operation(door.epoch(), 1);
    assert_eq!(
        turn(
            &mut door,
            1,
            CollectionOp::Open {
                app_id: APP.into(),
                name: "other".into()
            }
        ),
        CollectionReply::Opened(Err(OriginRefusal::Descriptor))
    );
    assert_eq!(
        turn(
            &mut door,
            1,
            CollectionOp::Open {
                app_id: "other".into(),
                name: NAME.into()
            }
        ),
        CollectionReply::Opened(Err(OriginRefusal::Descriptor))
    );
    assert_eq!(
        turn(
            &mut door,
            2,
            edit(op, zero, vec![Write::Add(row("a", "before open"))])
        ),
        refused(op, OriginRefusal::NotOpen)
    );
    assert_eq!(
        turn(&mut door, 3, read(Cut::Low, 1)),
        CollectionReply::Read(Err(OriginRefusal::NotOpen))
    );
    assert_eq!(observed.take_calls(), []);
    assert_eq!(door.head(), zero);
    opened(&mut door);
    observed.take_calls();
    let wrong_collection = CollectionOp::Edit(Edit {
        collection: collection_id(APP, "other").unwrap(),
        op,
        expected_head: zero,
        writes: vec![Write::Add(row("a", "wrong collection"))],
    });
    assert_eq!(
        turn(&mut door, 4, wrong_collection),
        refused(op, OriginRefusal::NotOpen)
    );
    assert_eq!(observed.take_calls(), []);
    assert_eq!(door.head(), zero);
    assert_eq!(door.writes(), Some(vec![]));
}

#[test]
fn only_the_bound_open_collection_can_be_addressed() {
    let root = root();
    addresses_collection(native(), &root.path().join("native"));
    addresses_collection(SqliteDirectory, &root.path().join("sqlite"));
}

#[test]
fn notes_binding_requires_the_single_text_key_in_ascending_order() {
    let root = root();
    let observed = Rc::new(Observed::default());
    let mut catalog = Catalog::notes();
    for (primary, order) in [
        (&[1][..], &[][..]),
        (
            &[1],
            &[Projection {
                field: 1,
                descending: true,
            }],
        ),
        (
            &[1],
            &[Projection {
                field: 2,
                descending: false,
            }],
        ),
        (&[1, 2], KEY_ORDER),
    ] {
        catalog.collections[0].primary = primary;
        catalog.collections[0].order = order;
        let sources = catalog.source();
        let descriptor = catalog.descriptor(&sources);
        let answer = Door::<_, ()>::launch(
            observed.directory(native()),
            &root.path().join("notes"),
            partition(&descriptor, 1),
            APP_COLLECTION,
        );
        assert!(matches!(answer, Err(Refused::Binding)));
        assert_eq!(observed.take_calls(), []);
    }
}

fn head_script(directory: impl StoreDirectory, path: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door =
        Door::launch(directory, path, partition(&descriptor, 1), APP_COLLECTION).unwrap();
    let zero = OriginHead::default();
    assert_eq!((door.head(), door.revision()), (zero, 1));
    opened(&mut door);
    assert_eq!((door.head(), door.revision()), (zero, 2));

    let writes = [
        Write::Add(row("c", "third")),
        Write::Add(row("a", "first")),
        Write::Add(row("b", "second")),
        Write::Put(row("c", "updated")),
        Write::Remove(position("a").key),
    ];
    for (index, write) in writes.into_iter().enumerate() {
        let seq = index as u64 + 1;
        let op = operation(door.epoch(), seq);
        // The expected head deliberately stays at zero.
        assert_eq!(
            turn(&mut door, index + 1, edit(op, zero, vec![write])),
            committed(op, seq)
        );
        assert_eq!(
            (door.head(), door.revision()),
            (
                OriginHead {
                    seq,
                    last_op: Some(op)
                },
                2 + seq
            )
        );
    }
    let head = door.head();
    let op = operation(door.epoch(), 6);
    assert_eq!(
        turn(&mut door, 6, edit(op, zero, vec![])),
        refused(op, OriginRefusal::EditSize(0))
    );
    assert_eq!((door.head(), door.revision()), (head, 7));
    assert_eq!(
        read_rows(&mut door, Cut::Low, 10),
        [presented("b", "second"), presented("c", "updated")]
    );
    assert_eq!((door.head(), door.revision()), (head, 7));

    let mut server = server();
    remote_add(&mut server, "d", "remote");
    door.install(server.request(&door.request().unwrap()));
    installed(door.step(), Installed::Installed);
    assert_eq!((door.head(), door.revision()), (head, 8));
    assert_eq!(
        read_rows(&mut door, Cut::Low, 10),
        [
            presented("b", "second"),
            presented("c", "updated"),
            presented("d", "remote")
        ]
    );
    assert_eq!((door.head(), door.revision()), (head, 8));
}

#[test]
fn head_tracks_only_saved_edits_and_rows_use_the_app_shape() {
    let root = root();
    head_script(native(), &root.path().join("native"));
    head_script(SqliteDirectory, &root.path().join("sqlite"));
}

fn relaunch<D: StoreDirectory>(directory: impl Fn() -> D, path: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door =
        Door::launch(directory(), path, partition(&descriptor, 1), APP_COLLECTION).unwrap();
    opened(&mut door);
    let epoch = door.epoch();
    let too_long = "x".repeat(65);
    let mut server = server();
    add(&mut door, "refused", &too_long);
    remote_add(&mut server, "confirmed", "kept on server");
    door.install(server.request(&door.request().unwrap()));
    installed(door.step(), Installed::Installed);
    add(&mut door, "pending", "waiting");
    let writes = door.writes().unwrap();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].refused, Some(1));
    assert_eq!(writes[1].refused, None);
    assert_eq!(door.waiting(), Some(1));
    assert_eq!(door.poll(writes[0].handle), Some(Ok(Poll::Refused(1))));
    assert_eq!(door.poll(writes[1].handle), Some(Ok(Poll::Pending)));
    drop(door);

    let mut door =
        Door::launch(directory(), path, partition(&descriptor, 2), APP_COLLECTION).unwrap();
    assert_eq!(door.epoch(), epoch + 1);
    assert_eq!(door.head(), OriginHead::default());
    assert_eq!(door.availability(), Availability::Opened);
    opened(&mut door);
    assert_eq!(door.head(), OriginHead::default());
    assert_eq!(door.writes(), Some(writes));
    assert_eq!(door.waiting(), Some(1));
    assert_eq!(
        read_rows(&mut door, Cut::Low, 10),
        [
            presented("confirmed", "kept on server"),
            presented("pending", "waiting")
        ]
    );
}

#[test]
fn relaunch_resets_the_head_and_preserves_pending_and_kept_writes() {
    let root = root();
    relaunch(native, &root.path().join("native"));
    relaunch(|| SqliteDirectory, &root.path().join("sqlite"));
}

fn hold_save<D: StoreDirectory>(
    door: &mut Door<'_, D, usize>,
    observed: &Observed,
    applied: bool,
) -> OperationId {
    let op = operation(door.epoch(), 1);
    lose_save(observed, applied);
    queue(
        door,
        1,
        edit(op, door.head(), vec![Write::Add(row("a", "uncertain"))]),
    );
    assert!(door.step().is_none(), "the unknown save has no answer");
    assert_eq!(door.availability(), Availability::Unsettled);
    assert_eq!(door.head(), OriginHead::default());
    op
}

fn lose_save(observed: &Observed, applied: bool) {
    observed.lose_commit.set(Some(applied));
    observed
        .refuse_open
        .set(Some(StoreRefusal::HostFailure("reopen failed".into())));
}

fn settles_unknown(directory: impl StoreDirectory, path: &Path, applied: bool) {
    let observed = Rc::new(Observed::default());
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door = Door::launch(
        observed.directory(directory),
        path,
        partition(&descriptor, 1),
        APP_COLLECTION,
    )
    .unwrap();
    opened(&mut door);
    let op = hold_save(&mut door, &observed, applied);
    let second = CollectionWork {
        capability: 4,
        op: edit(
            operation(door.epoch(), 2),
            door.head(),
            vec![Write::Remove(position("a").key)],
        ),
    };
    assert_eq!(door.post(second.clone()), Err(second));
    queue(&mut door, 2, read(Cut::Low, 10));
    queue(&mut door, 3, open());
    door.install(vec![]);
    observed.take_calls();
    assert!(
        door.step().is_none(),
        "the read must wait behind the held save"
    );
    assert!(
        door.step().is_none(),
        "the open must wait behind the held save"
    );
    assert_eq!(observed.take_calls(), []);
    observed.refuse_open.set(Some(StoreRefusal::Busy));
    assert!(door.recover().is_none());
    assert_eq!(door.availability(), Availability::Unsettled);
    assert!(door.step().is_none());

    let expected = if applied {
        committed(op, 1)
    } else {
        refused(op, OriginRefusal::Store(StoreWhy::RetryWhenAvailable))
    };
    assert_eq!(answered(door.recover(), 1), expected);
    assert_eq!(
        door.head(),
        if applied {
            OriginHead {
                seq: 1,
                last_op: Some(op),
            }
        } else {
            OriginHead::default()
        }
    );
    let rows = if applied {
        vec![presented("a", "uncertain")]
    } else {
        vec![]
    };
    assert_eq!(
        answered(door.step(), 2),
        CollectionReply::Read(Ok(OriginWindow {
            head: door.head(),
            rows
        }))
    );
    assert_eq!(
        answered(door.step(), 3),
        CollectionReply::Opened(Ok(door.head()))
    );
    installed(door.step(), Installed::NotAReply);
    assert!(door.step().is_none());
    assert!(door.recover().is_none(), "the edit is answered once");
}

#[test]
fn a_held_save_blocks_everything_until_recovery_settles_it() {
    let root = root();
    for applied in [true, false] {
        settles_unknown(
            native(),
            &root.path().join(format!("save-{applied}")),
            applied,
        );
    }
}

#[test]
fn sqlite_a_held_save_blocks_everything_until_recovery_settles_it() {
    let root = root();
    for applied in [true, false] {
        settles_unknown(
            SqliteDirectory,
            &root.path().join(format!("save-{applied}")),
            applied,
        );
    }
}

fn refusal_leaves_nothing(directory: impl StoreDirectory, path: &Path) {
    use OriginRefusal::*;
    let observed = Rc::new(Observed::default());
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door = Door::launch(
        observed.directory(directory),
        path,
        partition(&descriptor, 1),
        APP_COLLECTION,
    )
    .unwrap();
    let before_open = operation(door.epoch(), 1);
    let head = door.head();
    assert_eq!(
        turn(
            &mut door,
            1,
            edit(before_open, head, vec![Write::Add(row("a", "unopened"))])
        ),
        refused(before_open, NotOpen)
    );
    assert_eq!(door.head(), OriginHead::default());
    opened(&mut door);
    assert_eq!(door.writes(), Some(vec![]));
    assert_eq!(read_rows(&mut door, Cut::Low, 20), []);
    add(&mut door, "good", "after unopened");

    let bad = row("bad", "should never appear");
    let invalid = |reason| InvalidWrite { index: 0, reason };
    let wrong_collection = collection_id(APP, "other").unwrap();
    let right = descriptor.collections[0].id;
    let cases = [
        (wrong_collection, vec![Write::Add(bad.clone())], NotOpen),
        (right, vec![], EditSize(0)),
        (
            right,
            vec![Write::Add(bad.clone()), Write::Remove(position("good").key)],
            EditSize(2),
        ),
        (
            right,
            vec![Write::Add(Row {
                shape: 1,
                ..bad.clone()
            })],
            invalid(Invalid::Shape),
        ),
        (
            right,
            vec![Write::Put(Row {
                version: 1,
                ..bad.clone()
            })],
            invalid(Invalid::Shape),
        ),
        (
            right,
            vec![Write::Put(Row {
                fields: vec![Value::Text("bad".into())],
                ..bad.clone()
            })],
            invalid(Invalid::Projection),
        ),
        (
            right,
            vec![Write::Add(Row {
                fields: vec![Value::Text("bad".into()), Value::Bytes(vec![])],
                ..bad.clone()
            })],
            invalid(Invalid::Projection),
        ),
        (
            right,
            vec![Write::Remove(vec![Value::Bytes(vec![])])],
            invalid(Invalid::Projection),
        ),
        (
            right,
            vec![Write::Add(row("", "invalid key length"))],
            invalid(Invalid::Length),
        ),
        (
            right,
            vec![Write::Add(bad)],
            Store(StoreWhy::FreeSpaceAndRetry),
        ),
    ];
    for (index, (collection, writes, why)) in cases.into_iter().enumerate() {
        let head = door.head();
        let before = door.writes();
        let rows = read_rows(&mut door, Cut::Low, 20);
        let op = operation(door.epoch(), 10 + index as u64);
        let work = CollectionOp::Edit(Edit {
            collection,
            op,
            expected_head: head,
            writes,
        });
        if why == Store(StoreWhy::FreeSpaceAndRetry) {
            observed.refuse_commit.set(Some(StoreRefusal::Full));
        }
        assert_eq!(turn(&mut door, 1, work), refused(op, why));
        assert_eq!(door.head(), head);
        assert_eq!(door.writes(), before);
        assert_eq!(read_rows(&mut door, Cut::Low, 20), rows);
        add(&mut door, &format!("good-{index}"), "after refusal");
    }
}

#[test]
fn refused_writes_leave_no_rows_or_pending_writes() {
    let root = root();
    refusal_leaves_nothing(native(), &root.path().join("native"));
    refusal_leaves_nothing(SqliteDirectory, &root.path().join("sqlite"));
}

fn one_edit(directory: impl StoreDirectory, path: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door =
        Door::launch(directory, path, partition(&descriptor, 1), APP_COLLECTION).unwrap();
    let a = operation(door.epoch(), 1);
    let b = operation(door.epoch(), 2);
    let zero = door.head();
    queue(&mut door, 0, open());
    queue(&mut door, 1, edit(a, zero, vec![Write::Add(row("a", "a"))]));
    queue(&mut door, 2, read(Cut::Low, 10));
    queue(&mut door, 3, open());
    queue(&mut door, 4, read(Cut::Low, 10));
    let work = CollectionWork {
        capability: 5,
        op: edit(b, zero, vec![Write::Add(row("b", "b"))]),
    };
    assert_eq!(door.post(work.clone()), Err(work.clone()));
    assert_eq!(answered(door.step(), 0), CollectionReply::Opened(Ok(zero)));
    assert_eq!(door.post(work.clone()), Err(work.clone()));
    assert_eq!(answered(door.step(), 1), committed(a, 1));
    assert_eq!(door.post(work), Ok(()));
    let first_read = CollectionReply::Read(Ok(OriginWindow {
        head: door.head(),
        rows: vec![presented("a", "a")],
    }));
    assert_eq!(answered(door.step(), 2), first_read);
    assert_eq!(
        answered(door.step(), 3),
        CollectionReply::Opened(Ok(door.head()))
    );
    assert_eq!(answered(door.step(), 4), first_read);
    assert_eq!(answered(door.step(), 5), committed(b, 2));
    assert!(door.step().is_none());
}

#[test]
fn one_edit_slot_preserves_the_work_and_does_not_limit_open_or_read() {
    let root = root();
    one_edit(native(), &root.path().join("native"));
    one_edit(SqliteDirectory, &root.path().join("sqlite"));
}

fn cost<D: StoreDirectory>(directory: impl Fn() -> D, root: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let (door_store, writer_store) = (Rc::new(Observed::default()), Rc::new(Observed::default()));
    let config = partition(&descriptor, 1);
    let mut door = Door::launch(
        door_store.directory(directory()),
        &root.join("door"),
        config,
        APP_COLLECTION,
    )
    .unwrap();
    let mut writer = Writer::launch(
        writer_store.directory(directory()),
        &root.join("writer"),
        config,
    )
    .unwrap();
    opened(&mut door);
    writer.post(Posted {
        work: Work::Certify,
        capability: (),
    });
    assert!(matches!(
        writer.step().unwrap().reply,
        Reply::Certified(Availability::Ready)
    ));

    let mut server = server();
    for (added, retained, key) in [(0..1, 1, "b"), (1..7, 8, "a")] {
        for n in added {
            remote_add(&mut server, &format!("retained-{n}"), "old");
        }
        let reply = server.request(&door.request().unwrap());
        door.install(reply.clone());
        writer.post(Posted {
            work: Work::Install(reply),
            capability: (),
        });
        installed(door.step(), Installed::Installed);
        assert!(matches!(
            writer.step().unwrap().reply,
            Reply::Installed(Installed::Installed)
        ));
        assert_eq!(read_rows(&mut door, Cut::Low, 9).len(), retained);
        door_store.take_calls();
        writer_store.take_calls();

        add(&mut door, key, "new");
        writer.post(Posted {
            work: Work::Write {
                intent: Intent::Add {
                    key: key.as_bytes().to_vec(),
                    title: b"new".to_vec(),
                },
                edits: vec![],
            },
            capability: (),
        });
        assert!(matches!(
            writer.step().unwrap().reply,
            Reply::Written(Written::Saved { .. })
        ));
        let writer_calls = writer_store.take_calls();
        assert_eq!(
            door_store.take_calls(),
            writer_calls,
            "same store calls by kind as the writer alone"
        );
        assert_eq!(writer_calls, [Call::Get, Call::Commit(Durability::Strict)]);

        assert_eq!(read_rows(&mut door, Cut::Low, 1), [presented(key, "new")]);
        assert_eq!(door_store.take_calls(), [], "a read calls no store method");
        opened(&mut door);
        assert_eq!(
            door_store.take_calls(),
            [],
            "a repeated open calls no store method"
        );
    }
}

#[test]
fn plain_add_read_and_repeat_open_have_the_writer_cost() {
    cost(native, root().path());
}

#[test]
fn sqlite_plain_add_read_and_repeat_open_have_the_writer_cost() {
    cost(|| SqliteDirectory, root().path());
}

fn forward_reads(directory: impl StoreDirectory, path: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door =
        Door::launch(directory, path, partition(&descriptor, 1), APP_COLLECTION).unwrap();
    opened(&mut door);
    assert_eq!(read_rows(&mut door, Cut::Low, 4), []);
    add(&mut door, "c", "c");
    add(&mut door, "a", "a");
    add(&mut door, "b", "b");
    let rows = [
        presented("a", "a"),
        presented("b", "b"),
        presented("c", "c"),
    ];
    assert_eq!(read_rows(&mut door, Cut::Low, 0), []);
    assert_eq!(read_rows(&mut door, Cut::Low, 2), rows[..2]);
    assert_eq!(read_rows(&mut door, Cut::Low, 3), rows);
    assert_eq!(read_rows(&mut door, Cut::Low, 4), rows);
    assert_eq!(
        read_rows(&mut door, Cut::After(position("b")), 3),
        rows[2..]
    );
    assert_eq!(read_rows(&mut door, Cut::After(position("c")), 3), []);
    assert_eq!(
        read_rows(&mut door, Cut::Before(position("b")), 3),
        rows[1..]
    );
    assert_eq!(read_rows(&mut door, Cut::High, 3), []);
    let mismatched = Position {
        order: position("b").order,
        key: position("a").key,
    };
    assert_eq!(read_rows(&mut door, Cut::After(mismatched), 3), rows[1..]);
    let invalid = Position {
        order: vec![],
        key: position("a").key,
    };
    assert_eq!(
        turn(&mut door, 2, read(Cut::Before(invalid), 0)),
        CollectionReply::Read(Err(OriginRefusal::InvalidWindow(Invalid::Projection)))
    );

    let op = operation(door.epoch(), 4);
    let head = door.head();
    assert_eq!(
        turn(
            &mut door,
            4,
            edit(op, head, vec![Write::Put(row("b", "changed"))])
        ),
        committed(op, 4)
    );
    let op = operation(door.epoch(), 5);
    let head = door.head();
    assert_eq!(
        turn(
            &mut door,
            5,
            edit(op, head, vec![Write::Remove(position("a").key)])
        ),
        committed(op, 5)
    );
    assert_eq!(door.waiting(), Some(5));
    assert_eq!(
        read_rows(&mut door, Cut::Low, 5),
        [presented("b", "changed"), presented("c", "c")]
    );
}

#[test]
fn forward_reads_apply_pending_edits_and_respect_cuts_and_limits() {
    let root = root();
    forward_reads(native(), &root.path().join("native"));
    forward_reads(SqliteDirectory, &root.path().join("sqlite"));
}

fn posting_order(directory: impl StoreDirectory, path: &Path) {
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door =
        Door::launch(directory, path, partition(&descriptor, 1), APP_COLLECTION).unwrap();
    let mut server = server();
    remote_add(&mut server, "z", "remote");
    let stored = Stored::default();
    let (_, certification) =
        ReferenceClient::certify(&stored, true, INCARNATION, [1; 16], LIMITS).unwrap();
    let stored = Stored {
        head: certification.unwrap().head,
        ..stored
    };
    let reply = server.request(&ReferenceClient::request(&stored, LIMITS));

    let zero = door.head();
    let op = operation(door.epoch(), 1);
    queue(&mut door, 0, open());
    queue(
        &mut door,
        1,
        edit(op, zero, vec![Write::Add(row("a", "local"))]),
    );
    queue(&mut door, 2, read(Cut::Low, 3));
    door.install(reply);
    queue(&mut door, 3, read(Cut::Low, 3));
    assert_eq!(answered(door.step(), 0), CollectionReply::Opened(Ok(zero)));
    assert_eq!(answered(door.step(), 1), committed(op, 1));
    let head = door.head();
    assert_eq!(
        answered(door.step(), 2),
        CollectionReply::Read(Ok(OriginWindow {
            head,
            rows: vec![presented("a", "local")]
        }))
    );
    installed(door.step(), Installed::Installed);
    assert_eq!(
        answered(door.step(), 3),
        CollectionReply::Read(Ok(OriginWindow {
            head,
            rows: vec![presented("a", "local"), presented("z", "remote")]
        }))
    );
    assert!(door.step().is_none());
}

#[test]
fn install_runs_between_the_reads_posted_around_it() {
    let root = root();
    posting_order(native(), &root.path().join("native"));
    posting_order(SqliteDirectory, &root.path().join("sqlite"));
}

fn idle(directory: impl StoreDirectory, path: &Path) {
    let observed = Rc::new(Observed::default());
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door = Door::<_, usize>::launch(
        observed.directory(directory),
        path,
        partition(&descriptor, 1),
        APP_COLLECTION,
    )
    .unwrap();
    opened(&mut door);
    observed.take_calls();
    assert!(door.owed());
    *observed.maintain_replies.borrow_mut() = [true, false].into();
    assert!(door.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(door.owed());
    assert_eq!(door.tending(), None);

    observed.refuse_maintain.set(Some(StoreRefusal::Full));
    assert!(door.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(door.owed());
    assert_eq!(door.tending(), Some(StoreRefusal::Full));

    assert!(door.step().is_none());
    assert_eq!(observed.take_calls(), [Call::Maintain]);
    assert!(!door.owed());
    assert_eq!(door.tending(), None);
    assert!(door.step().is_none());
    assert_eq!(observed.take_calls(), []);
    assert_eq!(door.head(), OriginHead::default());
}

#[test]
fn idle_steps_pay_at_most_one_slice_and_show_the_writers_debt() {
    let root = root();
    idle(native(), &root.path().join("native"));
    idle(SqliteDirectory, &root.path().join("sqlite"));
}

fn retirement<D: StoreDirectory>(directory: impl Fn() -> D, path: &Path, held: Option<bool>) {
    let observed = Rc::new(Observed::default());
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut door = Door::launch(
        observed.directory(directory()),
        path,
        partition(&descriptor, 1),
        APP_COLLECTION,
    )
    .unwrap();
    opened(&mut door);
    let op = match held {
        Some(applied) => Some(hold_save(&mut door, &observed, applied)),
        None => {
            assert!(door.owed());
            observed
                .refuse_maintain
                .set(Some(StoreRefusal::HostFailure("maintenance failed".into())));
            observed
                .refuse_open
                .set(Some(StoreRefusal::HostFailure("reopen failed".into())));
            assert!(door.step().is_none());
            assert!(matches!(door.availability(), Availability::Failed(_)));
            None
        }
    };

    let next = operation(door.epoch(), 2);
    let zero = OriginHead::default();
    let next_edit = edit(next, zero, vec![Write::Add(row("b", "retired"))]);
    queue(&mut door, 2, read(Cut::Low, 10));
    queue(&mut door, 3, open());
    door.install(vec![0]);
    if held.is_none() {
        queue(&mut door, 4, next_edit.clone());
    }
    let mut later =
        Door::launch(directory(), path, partition(&descriptor, 2), APP_COLLECTION).unwrap();
    opened(&mut later);
    let expected_rows = if held == Some(true) {
        vec![presented("a", "uncertain")]
    } else {
        vec![]
    };
    assert_eq!(read_rows(&mut later, Cut::Low, 10), expected_rows);
    assert!(later.epoch() > door.epoch());
    drop(later);
    observed.take_calls();

    let answer = door.recover();
    if let Some(op) = op {
        assert_eq!(
            answered(answer, 1),
            CollectionReply::Edited(EditDelivery::Reconcile { op })
        );
        queue(&mut door, 4, next_edit.clone());
    } else {
        assert!(answer.is_none());
    }
    assert!(door.retired());
    assert_eq!(door.head(), zero);
    assert_eq!(
        door.failure(),
        Some(Failure::Load(Error::Collection(
            exact_collection_api::Refusal::LostAuthority
        )))
    );
    assert_eq!(observed.take_calls(), [Call::Open(door.epoch())]);

    let why = OriginRefusal::RecoveryRequired;
    for capability in [2, 5] {
        if capability == 5 {
            queue(&mut door, 5, read(Cut::Low, 10));
            queue(&mut door, 6, open());
            door.install(vec![1]);
            queue(&mut door, 7, next_edit.clone());
        }
        assert_eq!(
            answered(door.step(), capability),
            CollectionReply::Read(Err(why.clone()))
        );
        assert_eq!(
            answered(door.step(), capability + 1),
            CollectionReply::Opened(Err(why.clone()))
        );
        installed(door.step(), Installed::Unavailable(door.availability()));
        assert_eq!(
            answered(door.step(), capability + 2),
            refused(next, why.clone())
        );
        assert!(door.step().is_none());
        assert!(door.recover().is_none());
    }
    assert_eq!(door.head(), zero);
    assert!(!door.owed());
    assert_eq!(observed.take_calls(), []);
}

#[test]
fn retirement_reconciles_only_the_held_edit_and_drains_every_kind() {
    retirement(native, &root().path().join("notes"), Some(true));
}

#[test]
fn sqlite_retirement_reconciles_only_the_held_edit_and_drains_every_kind() {
    retirement(|| SqliteDirectory, &root().path().join("notes"), Some(true));
}

#[test]
fn retirement_also_reconciles_a_save_that_was_absent() {
    let root = root();
    retirement(native, &root.path().join("native"), Some(false));
    retirement(|| SqliteDirectory, &root.path().join("sqlite"), Some(false));
}

#[test]
fn retirement_without_a_held_call_drains_only_queued_work() {
    let root = root();
    retirement(native, &root.path().join("native"), None);
    retirement(|| SqliteDirectory, &root.path().join("sqlite"), None);
}

#[test]
fn session_quota_and_peer_mismatch_keep_their_existing_remedies() {
    let root = root();
    let path = root.path().join("native");
    let catalog = Catalog::notes();
    let sources = catalog.source();
    let descriptor = catalog.descriptor(&sources);
    let mut config = partition(&descriptor, 1);
    config.limits.pending = 1;
    let mut door = Door::launch(native(), &path, config, APP_COLLECTION).unwrap();
    opened(&mut door);
    add(&mut door, "a", "saved");
    let op = operation(door.epoch(), 2);
    let head = door.head();
    assert_eq!(
        turn(
            &mut door,
            2,
            edit(op, head, vec![Write::Add(row("b", "quota"))])
        ),
        refused(op, OriginRefusal::Store(StoreWhy::RetryWhenAvailable))
    );
    assert_eq!(door.head(), head);
    assert_eq!(door.waiting(), Some(1));
    assert_eq!(door.stopped(), Stopped::No);
    let mut other_peer = Server::start(INCARNATION + 1, ServerLimits::V1, 0);
    other_peer.register(config.installation);
    door.install(other_peer.request(&door.request().unwrap()));
    installed(door.step(), Installed::RefusedByServer(2));
    assert_eq!(door.stopped(), Stopped::WrongPeer);
    assert!(door.request().is_none());
    assert_eq!(read_rows(&mut door, Cut::Low, 1), [presented("a", "saved")]);
    drop(door);

    config.incarnation += 1;
    let mut door = Door::launch(native(), &path, config, APP_COLLECTION).unwrap();
    assert_eq!(door.failure(), Some(Failure::WrongPeer));
    assert_eq!(
        turn(&mut door, 0, open()),
        CollectionReply::Opened(Err(OriginRefusal::Store(StoreWhy::UseCompatibleBuild)))
    );
}
