use std::{collections::BTreeSet, path::Path, rc::Rc};

use exact_store_api::MAX_KEY_BYTES;
use exact_store_faults::{NativeCut, NativeOp};
use exact_store_file_host::NativeDirectory;
use exact_store_memory::Directories;
use exact_sync_api::{
    Availability, Batch, Commit, Dismissed, Edit, Head, Installed, Intent, Kept, NotSaved, Poll,
    Port, Session, Stored, ViewRow, Written,
};
use exact_sync_client::ReferenceClient;
use exact_sync_device::{DevicePort, Error};
use exact_sync_reference::Server;
use exact_sync_search::{
    judge::rows_after,
    store::{Contents, Fate},
    wire::{self, Reply, Verdict},
};

use crate::{
    native::{self, Files, PARTITION},
    session_road::road_driver::{
        add, add_at, assert_reads, caller_operation, draft, finish_second_device, handle,
        observe_road_end, refused_add, road_server, server, INCARNATION, INSTALLATION, LIMITS,
    },
    support::{memory_device, BINDING},
};

use super::native_carrier::{NativeCalls, NativeCarrier};

type Host = Session<ReferenceClient, ObservedPort>;

struct ObservedPort {
    device: DevicePort<NativeCarrier>,
    calls: Rc<NativeCalls>,
}

impl Port for ObservedPort {
    type Error = Error;

    fn load(&mut self) -> Result<(Stored, bool), Error> {
        let (stored, durable) = self.device.load()?;
        self.calls.loaded.set(stored.clone());
        Ok((stored, durable))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Error> {
        self.device.commit(batch)
    }
}

fn device(
    native: &Rc<NativeDirectory>,
    path: &Path,
    calls: &Rc<NativeCalls>,
) -> DevicePort<NativeCarrier> {
    DevicePort::new(
        NativeCarrier::new(Rc::clone(native), path.to_path_buf(), 1, Rc::clone(calls)),
        BINDING,
        LIMITS,
    )
}

fn open(native: &Rc<NativeDirectory>, path: &Path, calls: &Rc<NativeCalls>) -> (Host, Contents) {
    let host = Session::open(
        ObservedPort {
            device: device(native, path, calls),
            calls: Rc::clone(calls),
        },
        INCARNATION,
        INSTALLATION,
        LIMITS,
    );
    assert_eq!(host.availability(), Availability::Opened);
    (host, loaded_contents(calls))
}

fn loaded_contents(calls: &NativeCalls) -> Contents {
    Contents {
        stored: calls.loaded.take(),
        device_only: calls.drafts.take(),
    }
}

fn certify(host: &mut Host, contents: &Contents, calls: &NativeCalls) {
    let commits = calls.commits.get();
    assert_eq!(host.certify(), Availability::Ready);
    assert_eq!(
        calls.commits.get() - commits,
        usize::from(contents.stored.head.is_none() || !calls.durable.get()),
        "certificate must follow the store's durable receipt"
    );
}

const SECOND_DRAFT: &[u8] = b"second-draft";
const DISMISSED_TEXT: &[u8] = b"refused-text";
const REFUSED_EDIT: &[u8] = b"edit-of-unsaved-write";

fn draft_keys() -> BTreeSet<Vec<u8>> {
    [
        b"draft".as_slice(),
        SECOND_DRAFT,
        DISMISSED_TEXT,
        REFUSED_EDIT,
    ]
    .map(<[u8]>::to_vec)
    .into()
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Write(u64),
    Exchange { frontier: u64, strict: bool },
    Dismiss,
}

const STEPS: [Step; 7] = [
    Step::Write(1),
    Step::Write(2),
    Step::Write(3),
    Step::Exchange {
        frontier: 3,
        strict: false,
    },
    Step::Write(4),
    Step::Exchange {
        frontier: 4,
        strict: true,
    },
    Step::Dismiss,
];

fn edit(key: &[u8], value: &[u8]) -> Edit {
    Edit {
        key: key.to_vec(),
        value: Some(value.to_vec()),
    }
}

fn write_input(number: u64) -> (Intent, Vec<Edit>) {
    let key = wire::note_key(&INSTALLATION, 1);
    match number {
        1 => (add(), vec![draft(11), edit(SECOND_DRAFT, b"second")]),
        2 => (
            Intent::Replace {
                key,
                title: b"second".to_vec(),
            },
            vec![],
        ),
        3 => (Intent::Remove { key }, vec![]),
        4 => (refused_add(4), vec![]),
        _ => unreachable!(),
    }
}

fn dismissal_edit() -> Edit {
    edit(DISMISSED_TEXT, &caller_operation(&refused_add(4)).1)
}

fn expected_certificate() -> Contents {
    Contents {
        stored: Stored {
            head: Some(Head {
                incarnation: INCARNATION,
                installation: INSTALLATION,
                last_saved: 0,
                frontier: 0,
                strict_frontier: 0,
                frontier_chain: wire::chain0(&INSTALLATION, INCARNATION),
            }),
            ..Stored::default()
        },
        device_only: Default::default(),
    }
}

fn request(stored: &Stored) -> Vec<u8> {
    let head = stored.head.as_ref().unwrap();
    let ops: Vec<_> = stored
        .pending
        .values()
        .take(usize::from(LIMITS.run))
        .cloned()
        .collect();
    let chain = ops.iter().fold(head.frontier_chain, |chain, op| {
        wire::chain_next(&chain, op)
    });
    wire::encode_request(&wire::Request {
        incarnation: INCARNATION,
        installation: INSTALLATION,
        base: stored.position,
        acknowledged: head.strict_frontier,
        first: head.frontier + 1,
        chain,
        ops,
    })
}

fn expect_reply(expected: &mut Stored, reply: &[u8], frontier: u64, strict: bool) {
    let Reply::Response(reply) = wire::decode_reply(reply, LIMITS.rows, LIMITS.kept) else {
        panic!("the registered installation must get a readable reply");
    };
    assert_eq!(reply.frontier, frontier);
    let head = expected.head.as_mut().unwrap();
    let mut chain = head.frontier_chain;
    for (number, verdict) in reply
        .outcomes
        .iter()
        .copied()
        .filter(|(n, _)| *n > head.frontier)
    {
        let operation = expected.pending.remove(&number).unwrap();
        chain = wire::chain_next(&chain, &operation);
        if let Verdict::Refused(reason) = verdict {
            assert_eq!((number, reason), (4, 1));
            expected.kept.insert(number, Kept { operation, reason });
        }
    }
    assert_eq!(reply.chain, chain);
    expected.confirmed = rows_after(&expected.confirmed, &reply);
    expected.position = reply.position;
    head.frontier = frontier;
    head.frontier_chain = chain;
    if strict {
        head.strict_frontier = frontier;
    }
    assert_eq!(expected.kept.contains_key(&4), strict);
}

enum Call {
    Write {
        number: u64,
        key: Option<Vec<u8>>,
        intent: Intent,
        edits: Vec<Edit>,
    },
    Install(Vec<u8>),
    Dismiss(Edit),
}

impl Call {
    fn send(&self, host: &mut Host, fate: Fate) {
        match self {
            Self::Write {
                number,
                key,
                intent,
                edits,
            } => {
                let expected = if fate == Fate::NotAppliedLost {
                    Written::NotApplied
                } else {
                    Written::Saved {
                        handle: handle(*number),
                        key: key.clone(),
                    }
                };
                assert_eq!(
                    host.write(intent, edits),
                    expected,
                    "wrong issued number or write settlement after the stored prefix"
                );
            }
            Self::Install(reply) => {
                let expected = if fate == Fate::Returned {
                    Installed::Installed
                } else {
                    Installed::Reopened
                };
                assert_eq!(host.install(reply), expected);
            }
            Self::Dismiss(edit) => {
                let expected = if fate == Fate::NotAppliedLost {
                    Dismissed::NotApplied
                } else {
                    Dismissed::Dismissed
                };
                assert_eq!(
                    host.dismiss(handle(4), std::slice::from_ref(edit)),
                    expected
                );
            }
        }
    }
}

impl Step {
    fn strict(self) -> bool {
        !matches!(self, Self::Exchange { strict: false, .. })
    }

    fn prepare(self, host: &Host, server: &mut Server, expected: &mut Contents) -> Call {
        match self {
            Self::Write(number) => {
                let (intent, edits) = write_input(number);
                let (key, operation) = caller_operation(&intent);
                let head = expected.stored.head.as_mut().unwrap();
                assert_eq!(head.last_saved + 1, number);
                head.last_saved = number;
                head.strict_frontier = head.frontier;
                assert!(expected.stored.pending.insert(number, operation).is_none());
                for edit in &edits {
                    expected
                        .device_only
                        .insert(edit.key.clone(), edit.value.clone().unwrap());
                }
                Call::Write {
                    number,
                    key,
                    intent,
                    edits,
                }
            }
            Self::Exchange { frontier, strict } => {
                let request = request(&expected.stored);
                assert_eq!(host.request().unwrap(), request);
                let reply = server.request(&request);
                expect_reply(&mut expected.stored, &reply, frontier, strict);
                Call::Install(reply)
            }
            Self::Dismiss => {
                let edit = dismissal_edit();
                assert!(expected.stored.kept.remove(&4).is_some());
                expected
                    .device_only
                    .insert(edit.key.clone(), edit.value.clone().unwrap());
                Call::Dismiss(edit)
            }
        }
    }

    fn call(self, host: &mut Host, server: &mut Server, expected: &mut Contents) {
        self.prepare(host, server, expected)
            .send(host, Fate::Returned);
    }
}

fn refused_writes(host: &mut Host) {
    let marker = edit(REFUSED_EDIT, b"must stay absent");
    assert_eq!(
        host.write(
            &Intent::Remove { key: vec![] },
            std::slice::from_ref(&marker)
        ),
        Written::NotSaved(NotSaved::NotAnOperation)
    );
    let too_large = Edit {
        key: vec![0x2a; MAX_KEY_BYTES + 1],
        value: Some(vec![1]),
    };
    assert_eq!(host.write(&add(), &[marker, too_large]), Written::TooLarge);
}

struct Segment {
    calls: Vec<NativeOp>,
    after: usize,
    step: Option<Step>,
    strict: bool,
    server: Server,
    server_frontier: u64,
}

struct History {
    images: Vec<Contents>,
    segments: Vec<Segment>,
}

fn record(
    native: &Rc<NativeDirectory>,
    path: &Path,
    layers: (&mut NativeCut, &mut NativeCut),
) -> History {
    const EPOCH: u64 = 1;
    drop(native.create(path, PARTITION, EPOCH).unwrap());
    // Lay out the schema before the sync store has an installation.
    drop(device(native, path, &Rc::default()).load().unwrap());
    native::tree(path, layers.0, layers.1);
    native.take_file_operations();

    let calls = Rc::new(NativeCalls {
        draft_keys: draft_keys(),
        ..NativeCalls::default()
    });
    let mut server = road_server();
    let mut history = History {
        images: vec![],
        segments: vec![],
    };
    let mut server_frontier = 0;
    let mut segment = |image: &Contents, step, strict, server: &Server| {
        let after = history.images.len();
        if let Some(Step::Exchange { frontier, .. }) = step {
            server_frontier = frontier;
        }
        history.images.push(image.clone());
        history.segments.push(Segment {
            calls: native.take_file_operations(),
            after,
            step,
            strict,
            server: server.clone(),
            server_frontier,
        });
    };

    let (mut host, blank) = open(native, path, &calls);
    assert_eq!(
        blank,
        Contents {
            stored: Stored::default(),
            device_only: Default::default()
        }
    );
    segment(&blank, None, false, &server);
    certify(&mut host, &blank, &calls);
    let mut expected = expected_certificate();
    segment(&expected, None, true, &server);
    refused_writes(&mut host);
    // Both answers left the same state. Their store calls still have stop boundaries.
    let refused_calls = native.take_file_operations();
    for step in STEPS {
        step.call(&mut host, &mut server, &mut expected);
        assert_reads(&host, &expected.stored);
        segment(&expected, Some(step), step.strict(), &server);
    }
    history.segments[2].calls.splice(0..0, refused_calls);
    drop(host);
    history
}

fn finish(
    mut host: Host,
    mut expected: Contents,
    mut server: Server,
    prefix: usize,
    native: &Rc<NativeDirectory>,
    path: &Path,
) {
    if prefix == 0 {
        expected = expected_certificate();
    }
    for &step in &STEPS[prefix.saturating_sub(1)..] {
        step.call(&mut host, &mut server, &mut expected);
    }

    let directories = Rc::new(Directories::default());
    let mut peer = finish_second_device(memory_device(&directories, 1), &mut server);
    for _ in 0..2 {
        let reply = server.request(&host.request().unwrap());
        assert!(matches!(
            host.install(&reply),
            Installed::Installed | Installed::NothingNew
        ));
        let reply = server.request(&peer.request().unwrap());
        assert!(matches!(
            peer.install(&reply),
            Installed::Installed | Installed::NothingNew
        ));
    }
    let (position, rows) = observe_road_end(&server);
    let window: Vec<_> = rows
        .iter()
        .map(|(key, row)| ViewRow {
            key: key.clone(),
            row: row.clone(),
            pending: false,
        })
        .collect();
    assert_eq!(host.window().as_ref(), Some(&window));
    assert_eq!(peer.window().as_ref(), Some(&window));
    assert_eq!(host.writes(), Some(vec![]));
    assert_eq!(peer.writes(), Some(vec![]));
    assert_eq!(host.waiting(), Some(0));
    assert_eq!(peer.waiting(), Some(0));
    assert_eq!(host.poll(handle(4)), Some(Ok(Poll::Settled)));
    drop(host);
    drop(peer);

    let calls = Rc::new(NativeCalls {
        draft_keys: draft_keys(),
        ..NativeCalls::default()
    });
    let mut port = device(native, path, &calls);
    let (first, _) = port.load().unwrap();
    assert_eq!(calls.drafts.take(), expected.device_only);
    let (second, _) = memory_device(&directories, 1).load().unwrap();
    for (stored, n) in [(first, 4), (second, 3)] {
        assert_eq!(stored.position, position);
        assert_eq!(stored.confirmed, rows);
        assert_eq!(stored.last_saved(), n);
        assert_eq!(stored.frontier(), n);
        assert!(stored.pending.is_empty());
        assert!(stored.kept.is_empty());
    }
}

#[derive(Default)]
struct Counts {
    stops: usize,
    cuts: usize,
    generated: usize,
    opens: usize,
    distinct: usize,
    roads: usize,
    sampled: usize,
    peak_cached_bytes: usize,
}

struct Judge<'a> {
    native: Rc<NativeDirectory>,
    root: &'a Path,
    history: &'a History,
    seen: std::collections::BTreeMap<native::ImageKey, usize>,
    finished: BTreeSet<(usize, u64)>,
    unanswered_writes: BTreeSet<(u64, bool)>,
    relaxed_cut_outcomes: BTreeSet<bool>,
    cached_bytes: usize,
    counts: &'a mut Counts,
}

impl Judge<'_> {
    fn image(&mut self, image: Files, segment: &Segment) -> usize {
        let key = native::image_key(image);
        let previous = self.seen.get(&key).copied();
        // The same recovered store prefix can see a different server after a lost install.
        let phase = segment.server_frontier;
        if let Some(prefix) = previous {
            if self.finished.contains(&(prefix, phase)) {
                return prefix;
            }
        }

        let directory = tempfile::tempdir_in(self.root).unwrap();
        native::write_image(directory.path(), &key);
        let calls = Rc::new(NativeCalls {
            draft_keys: draft_keys(),
            ..NativeCalls::default()
        });
        let (mut host, found) = open(&self.native, directory.path(), &calls);
        let prefix = self
            .history
            .images
            .iter()
            .position(|image| *image == found)
            .unwrap_or_else(|| {
                panic!(
                    "recovered a partial or unissued batch during {:?}: {found:?}",
                    segment.step
                )
            });
        certify(&mut host, &found, &calls);
        if prefix == 0 {
            assert_reads(&host, &expected_certificate().stored);
        } else {
            assert_reads(&host, &found.stored);
        }
        let last = found.stored.last_saved();
        let poll = if last == 0 {
            Poll::NotSaved
        } else if let Some(kept) = found.stored.kept.get(&last) {
            Poll::Refused(kept.reason)
        } else if found.stored.pending.contains_key(&last) {
            Poll::Pending
        } else {
            Poll::Settled
        };
        assert_eq!(host.poll(handle(last)), Some(Ok(poll)));
        assert_eq!(host.poll(handle(last + 1)), Some(Ok(Poll::NotSaved)));

        if self.finished.insert((prefix, phase)) {
            finish(
                host,
                found,
                segment.server.clone(),
                prefix,
                &self.native,
                directory.path(),
            );
            self.counts.roads += 1;
        }
        self.counts.opens += 1;
        if previous.is_none() {
            self.counts.distinct += 1;
            self.cached_bytes += key.iter().map(|(_, _, bytes)| bytes.len()).sum::<usize>();
            self.seen.insert(key, prefix);
        }
        prefix
    }

    fn stop(
        &mut self,
        cache: &NativeCut,
        path: &Path,
        segment: &Segment,
        cached: &mut Option<usize>,
        returned: bool,
    ) {
        let stop = cached.get_or_insert_with(|| {
            let mut stop = None;
            cache.images(path, |image| {
                assert!(stop.replace(self.image(image, segment)).is_none());
            });
            stop.unwrap()
        });
        let before = segment.after.saturating_sub(1);
        let stop_floor = if returned { segment.after } else { before };
        assert!(
            (stop_floor..=segment.after).contains(stop),
            "process-stop prefix {stop} outside {stop_floor}..={} at step {}",
            segment.after,
            segment.after
        );
        if let Some(Step::Write(number)) = segment.step {
            if !returned {
                self.unanswered_writes
                    .insert((number, *stop == segment.after));
            }
        }
        self.counts.stops += 1;
    }

    fn cut(
        &mut self,
        medium: &NativeCut,
        path: &Path,
        segment: &Segment,
        cached: &mut Option<Vec<usize>>,
        returned: bool,
        strict_floor: usize,
        full: bool,
    ) {
        let cuts = cached.get_or_insert_with(|| {
            let mut cuts = Vec::new();
            let mut last = None;
            medium.images(path, |image| {
                self.counts.generated += 1;
                if full || cuts.is_empty() {
                    cuts.push(self.image(image, segment));
                } else {
                    last = Some(image);
                }
            });
            if let Some(last) = last {
                cuts.push(self.image(last, segment));
            }
            cuts
        });
        for cut in cuts.iter().copied() {
            assert!(
                (strict_floor..=segment.after).contains(&cut),
                "power-cut prefix {cut} outside {strict_floor}..={} at step {}, returned {returned}",
                segment.after, segment.after
            );
        }
        if returned && matches!(segment.step, Some(Step::Exchange { strict: false, .. })) {
            self.relaxed_cut_outcomes
                .extend(cuts.iter().map(|&prefix| prefix == segment.after));
        }
        self.counts.cuts += cuts.len();
    }
}

fn run_native_session(whole_medium: bool, media: &[Option<u8>]) {
    let mut counts = Counts::default();
    for &previous_owner in media {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store");
        let mut native = NativeDirectory::new(PARTITION, Default::default());
        native.record_file_operations();
        let native = Rc::new(native);
        let (mut medium, mut cache) = (NativeCut::default(), NativeCut::default());
        if let Some(byte) = previous_owner {
            medium.previous_owner(vec![byte; 64 * 1024]);
        }
        let history = record(&native, &path, (&mut medium, &mut cache));
        let mut judge = Judge {
            native: Rc::new(NativeDirectory::new(PARTITION, Default::default())),
            root: root.path(),
            history: &history,
            seen: Default::default(),
            finished: BTreeSet::new(),
            unanswered_writes: BTreeSet::new(),
            relaxed_cut_outcomes: BTreeSet::new(),
            cached_bytes: 0,
            counts: &mut counts,
        };
        let mut strict_floor = 0;
        for segment in &history.segments {
            let (mut stopped, mut cut) = (None, None);
            for call in &segment.calls {
                judge.stop(&cache, &path, segment, &mut stopped, false);
                if whole_medium {
                    judge.cut(
                        &medium,
                        &path,
                        segment,
                        &mut cut,
                        false,
                        strict_floor,
                        whole_medium,
                    );
                }
                if call.changes() {
                    medium.step(call);
                    native::keep_cache(&mut cache, call);
                    cut = None;
                    if !matches!(call, NativeOp::Sync(_) | NativeOp::Directory(_)) {
                        stopped = None;
                    }
                }
            }
            // The final file call can finish before the session receives its answer.
            judge.stop(&cache, &path, segment, &mut stopped, false);
            if whole_medium {
                judge.cut(
                    &medium,
                    &path,
                    segment,
                    &mut cut,
                    false,
                    strict_floor,
                    whole_medium,
                );
            }
            if segment.strict {
                strict_floor = segment.after;
            }
            judge.stop(&cache, &path, segment, &mut stopped, true);
            // The default opens the explorer's first and last images after a returned
            // strict certificate and a returned relaxed install. The hourly run opens every image.
            if whole_medium
                || segment.after == 1
                || matches!(segment.step, Some(Step::Exchange { strict: false, .. }))
            {
                judge.cut(
                    &medium,
                    &path,
                    segment,
                    &mut cut,
                    true,
                    strict_floor,
                    whole_medium,
                );
            }
        }
        assert_eq!(
            judge
                .finished
                .iter()
                .map(|&(prefix, _)| prefix)
                .collect::<BTreeSet<_>>(),
            (0..history.images.len()).collect(),
            "recoveries must cover every whole prefix"
        );
        assert_eq!(
            judge.unanswered_writes,
            (1..=4)
                .flat_map(|number| [(number, false), (number, true)])
                .collect(),
            "process stops must cover both possible outcomes before every write returns"
        );
        if whole_medium {
            assert_eq!(judge.relaxed_cut_outcomes, [false, true].into());
        }
        judge.counts.peak_cached_bytes = judge.counts.peak_cached_bytes.max(judge.cached_bytes);
        counts.sampled += medium.sampled();

        let calls = Rc::new(NativeCalls::default());
        calls.withhold_receipt.set(true);
        let (mut host, stored) = open(&native, &path, &calls);
        assert!(stored.stored.head.is_some());
        assert!(!calls.durable.get());
        certify(&mut host, &stored, &calls);
    }
    println!(
        "native session roads: {} stop boundaries, {} power-cut images checked ({} generated, {} sampled searches), {} distinct images, {} reopens, {} completed roads, {} peak cached file bytes",
        counts.stops, counts.cuts, counts.generated, counts.sampled, counts.distinct, counts.opens, counts.roads, counts.peak_cached_bytes,
    );
}

/// A debug build's native open and session path runs close to the 2 MiB test thread, so
/// each check runs on its own 8 MiB thread.
fn on_a_deep_stack(check: fn()) {
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn native_session_stops_and_power_cuts() {
    on_a_deep_stack(stops_and_power_cuts);
}

fn stops_and_power_cuts() {
    run_native_session(false, &[None]);
}

#[test]
fn native_session_reopens_with_the_key_given_to_add() {
    on_a_deep_stack(reopens_with_the_key_given_to_add);
}

fn reopens_with_the_key_given_to_add() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store");
    let native = Rc::new(NativeDirectory::new(PARTITION, Default::default()));
    drop(native.create(&path, PARTITION, 1).unwrap());
    let calls = Rc::new(NativeCalls::default());
    let (mut host, blank) = open(&native, &path, &calls);
    certify(&mut host, &blank, &calls);

    let key = b"a1".to_vec();
    let intent = Intent::Add {
        key: key.clone(),
        title: b"first".to_vec(),
    };
    assert_eq!(
        host.write(&intent, &[]),
        Written::Saved {
            handle: handle(1),
            key: Some(key.clone()),
        }
    );
    let pending = host.window().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].key, key);
    assert!(pending[0].pending);
    let reply = server().request(&host.request().unwrap());
    assert_eq!(host.install(&reply), Installed::Installed);
    drop(host);

    let (mut reopened, loaded) = open(&native, &path, &calls);
    assert_eq!(
        loaded.stored.confirmed,
        [(key.clone(), pending[0].row.clone())].into()
    );
    let confirmed = vec![ViewRow {
        pending: false,
        ..pending[0].clone()
    }];
    certify(&mut reopened, &loaded, &calls);
    assert_eq!(reopened.window(), Some(confirmed));
}

#[test]
fn native_session_reopens_a_pending_add_with_its_exact_key() {
    on_a_deep_stack(reopens_a_pending_add_with_its_exact_key);
}

fn reopens_a_pending_add_with_its_exact_key() {
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let path = root.path().join("store");
    let native = Rc::new(NativeDirectory::new(PARTITION, Default::default()));
    drop(native.create(&path, PARTITION, 1).unwrap());
    let calls = Rc::new(NativeCalls::default());
    let (mut host, blank) = open(&native, &path, &calls);
    certify(&mut host, &blank, &calls);

    let key = b"A\0\xc3\xa9Z".to_vec();
    let intent = Intent::Add {
        key: key.clone(),
        title: b"first".to_vec(),
    };
    assert_eq!(
        host.write(&intent, &[]),
        Written::Saved {
            handle: handle(1),
            key: Some(key.clone()),
        }
    );
    let (_, operation) = caller_operation(&intent);
    let saved = [exact_sync_api::Write {
        handle: handle(1),
        operation: operation.clone(),
        refused: None,
    }];
    assert_eq!(host.writes().unwrap(), saved);
    drop(host);

    let (mut reopened, loaded) = open(&native, &path, &calls);
    certify(&mut reopened, &loaded, &calls);
    assert_eq!(
        reopened.writes().unwrap(),
        saved,
        "reopened pending operation"
    );
    assert_eq!(
        reopened.window().unwrap(),
        [ViewRow {
            key,
            row: wire::encode_row(b"first", b""),
            pending: true,
        }]
    );
    let request = reopened.request().unwrap();
    assert_eq!(
        wire::decode_request(&request, LIMITS.run).unwrap().ops,
        [operation]
    );
}

#[test]
fn native_session_reopens_with_unknown_refusal() {
    on_a_deep_stack(reopens_with_unknown_refusal);
}

fn reopens_with_unknown_refusal() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store");
    let native = Rc::new(NativeDirectory::new(PARTITION, Default::default()));
    drop(native.create(&path, PARTITION, 1).unwrap());
    let calls = Rc::new(NativeCalls::default());
    let (mut host, blank) = open(&native, &path, &calls);
    certify(&mut host, &blank, &calls);

    let first = refused_add(1);
    let second = add_at(INSTALLATION, 2);
    let (_, first_op) = caller_operation(&first);
    let (second_key, _) = caller_operation(&second);
    let second_key = second_key.unwrap();
    for (number, intent) in [(1, first), (2, second)] {
        let (key, _) = caller_operation(&intent);
        Call::Write {
            number,
            key,
            intent,
            edits: vec![],
        }
        .send(&mut host, Fate::Returned);
    }
    let mut server = road_server();
    let reply = server.request(&host.request().unwrap());
    let Reply::Response(mut reply) = wire::decode_reply(&reply, LIMITS.rows, LIMITS.kept) else {
        panic!("the registered installation must get a response");
    };
    assert_eq!(
        reply.outcomes,
        [(1, Verdict::Refused(1)), (2, Verdict::Accepted)]
    );
    reply.outcomes[0].1 = Verdict::Refused(9);

    let commits = calls.commits.get();
    assert_eq!(
        (host.install(&wire::encode_response(&reply)), host.waiting()),
        (Installed::Installed, Some(0))
    );
    assert_eq!(calls.commits.get(), commits + 1);
    let writes = host.writes().unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].handle, handle(1));
    assert_eq!(writes[0].refused, Some(9));
    assert_eq!(writes[0].operation, first_op);
    assert_eq!(host.poll(handle(1)), Some(Ok(Poll::Refused(9))));
    assert_eq!(host.poll(handle(2)), Some(Ok(Poll::Settled)));
    assert!(host
        .window()
        .unwrap()
        .iter()
        .any(|row| row.key == second_key && !row.pending));
    drop(host);

    let (mut reopened, loaded) = open(&native, &path, &calls);
    assert!(calls.durable.get());
    assert!(loaded.stored.pending.is_empty());
    assert_eq!(loaded.stored.kept[&1].reason, 9);
    assert_eq!(loaded.stored.head.as_ref().unwrap().strict_frontier, 2);
    certify(&mut reopened, &loaded, &calls);
    assert_eq!(reopened.writes(), Some(writes));
    assert_eq!(reopened.poll(handle(1)), Some(Ok(Poll::Refused(9))));
    assert_eq!(reopened.poll(handle(2)), Some(Ok(Poll::Settled)));
    assert_eq!(reopened.dismiss(handle(1), &[]), Dismissed::Dismissed);
    assert!(reopened.writes().unwrap().is_empty());
}

#[test]
#[ignore = "hourly release native session stop and cut exploration"]
fn hourly_native_session_stops_and_power_cuts() {
    run_native_session(true, &[None, Some(0x5a)]);
}

#[test]
#[ignore = "hourly release native road with lost answers and process stops"]
fn hourly_native_session_lost_answers() {
    let mut cases = [0; 2];
    for (index, fate) in [Fate::AppliedLost, Fate::NotAppliedLost]
        .into_iter()
        .enumerate()
    {
        for (target, step) in STEPS.into_iter().enumerate() {
            run_lost_answer(target, fate);
            cases[index] += 1;
            println!("{step:?}, {fate:?}: reopened and finished the road");
        }
    }
    assert_eq!(cases, [7, 7]);
    println!(
        "native road lost answers: {} with the batch applied, {} absent",
        cases[0], cases[1]
    );
}

fn run_lost_answer(target: usize, fate: Fate) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("store");
    let native = Rc::new(NativeDirectory::new(PARTITION, Default::default()));
    drop(native.create(&path, PARTITION, 1).unwrap());
    let calls = Rc::new(NativeCalls {
        draft_keys: draft_keys(),
        ..NativeCalls::default()
    });
    let (mut host, blank) = open(&native, &path, &calls);
    certify(&mut host, &blank, &calls);
    let mut expected = expected_certificate();
    let mut server = road_server();
    for (index, step) in STEPS.into_iter().enumerate() {
        if index != target {
            step.call(&mut host, &mut server, &mut expected);
            continue;
        }
        let before = expected.clone();
        let call = step.prepare(&host, &mut server, &mut expected);
        let opens = calls.opens.get();
        let commits = calls.commits.get();
        calls.fate.set(fate);
        call.send(&mut host, fate);
        assert_eq!(host.availability(), Availability::Ready);
        assert_eq!(calls.opens.get(), opens + 1, "{step:?} {fate:?}");
        assert_eq!(calls.commits.get(), commits + 1, "{step:?} {fate:?}");
        let after = if fate == Fate::AppliedLost {
            &expected
        } else {
            &before
        };
        assert_eq!(&loaded_contents(&calls), after, "{step:?} {fate:?}");
        assert_reads(&host, &after.stored);

        drop(host);
        let (mut restarted, stored) = open(&native, &path, &calls);
        assert_eq!(&stored, after, "process stop after {step:?} {fate:?}");
        certify(&mut restarted, &stored, &calls);
        assert_reads(&restarted, &after.stored);
        if fate == Fate::NotAppliedLost {
            call.send(&mut restarted, Fate::Returned);
        }
        host = restarted;
    }
    finish(host, expected, server, STEPS.len() + 1, &native, &path);
}
