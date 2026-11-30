#[path = "native_carrier.rs"]
mod native_carrier;
#[path = "native_session.rs"]
mod native_session;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    ops::RangeInclusive,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use exact_store_api::StoreDirectory;
use exact_store_faults::{NativeCut, NativeOp};
use exact_store_file_host::NativeDirectory;
use exact_sync_api::{Batch, Commit, Fork, Port};
use exact_sync_device::CollectionPort;
use exact_sync_search::store::{Contents, Fate, ModelPort};

use crate::{
    changed::{Candidate, Change},
    support::{device, generated, head, CollectionOn, LIMITS},
};

pub(super) const PARTITION: u128 = 7;
pub(super) type Files = BTreeMap<String, Vec<u8>>;
pub(super) type ImageKey = Vec<(String, usize, Box<[u8]>)>;

struct Segment {
    calls: Vec<NativeOp>,
    before: u64,
    after: u64,
    before_return: RangeInclusive<u64>,
    after_return: RangeInclusive<u64>,
}

#[derive(Default)]
struct Counts {
    commits: usize,
    relaxed: usize,
    restarts: usize,
    stops: usize,
    cuts: usize,
    sampled: usize,
    opens: usize,
}

pub(super) fn tree(path: &Path, medium: &mut NativeCut, cache: &mut NativeCut) {
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        let metadata = path.metadata().unwrap();
        if metadata.is_dir() {
            medium.folder(path.clone());
            cache.folder(path.clone());
            tree(&path, medium, cache);
        } else {
            let bytes = fs::read(&path).unwrap();
            medium.existing(path.clone(), metadata.ino(), bytes.clone());
            cache.existing(path, metadata.ino(), bytes);
        }
    }
}

struct History {
    contents: Vec<Contents>,
    draft_keys: BTreeSet<Vec<u8>>,
    segments: Vec<Segment>,
}

fn cut_range(model: &ModelPort, seq: u64, contents: &[Contents]) -> RangeInclusive<u64> {
    let points = model.cut_points();
    for keep in 0..points {
        let mut replay = model.clone();
        assert!(replay.power_cut(keep));
        let recovered = seq as usize + 1 - points + keep;
        assert_eq!(replay.contents(), &contents[recovered]);
    }
    (seq + 1 - points as u64)..=seq
}

fn record(
    native: &mut NativeDirectory,
    path: &Path,
    layers: (&mut NativeCut, &mut NativeCut),
    seed: u64,
    steps: usize,
    count: &mut Counts,
    change: Option<Change>,
) -> History {
    native.record_file_operations();
    let collection = CollectionOn::new(native.create(path, PARTITION, 1).unwrap());
    let mut port = Candidate::new(collection, change);
    assert_eq!(port.load().unwrap().0, Default::default());
    tree(path, layers.0, layers.1);
    native.take_file_operations();

    let mut model = ModelPort::new(LIMITS, usize::MAX);
    let mut history = History {
        contents: vec![model.contents().clone()],
        draft_keys: BTreeSet::new(),
        segments: vec![],
    };
    for step in 0..steps {
        let batch = if step == 0 {
            Batch {
                strict: true,
                head: Some(head()),
                ..Batch::default()
            }
        } else {
            generated::batch(
                seed,
                if step == 2 { 6 } else { step + 2 },
                &model.contents().stored,
            )
        };
        if model.contents().stored.admit(&batch, LIMITS).is_err() {
            continue;
        }
        let before = (history.contents.len() - 1) as u64;
        let after = before + 1;
        history
            .draft_keys
            .extend(batch.device_only.iter().map(|edit| edit.key.clone()));

        // A lost strict reply can leave the new batch without making an earlier point impossible.
        let mut interrupted = model.fork();
        interrupted.choose_fate(Fate::AppliedLost);
        assert_eq!(interrupted.commit(&batch), Commit::Unknown);
        assert_eq!(port.commit(&batch), Commit::Applied, "native step {step}");
        let calls = native.take_file_operations();
        assert!(calls.iter().any(|op| matches!(op, NativeOp::Write(..))));
        assert_eq!(model.commit(&batch), Commit::Applied);
        history.contents.push(model.contents().clone());
        history.segments.push(Segment {
            calls,
            before,
            after,
            before_return: cut_range(&interrupted, after, &history.contents),
            after_return: cut_range(&model, after, &history.contents),
        });
        count.commits += 1;
        count.relaxed += usize::from(!batch.strict);
    }

    drop(port);
    let mut reopened = device(native.open(path, 2).unwrap());
    assert_eq!(
        reopened.load().unwrap(),
        (model.contents().stored.clone(), true)
    );
    assert_eq!(
        reopened.into_inner().drafts(&history.draft_keys),
        model.contents().device_only
    );
    count.restarts += 1;
    history
}

/// A stopped process leaves the kernel's cached image available to the next process.
pub(super) fn keep_cache(cache: &mut NativeCut, call: &NativeOp) {
    cache.step(call);
    match call {
        NativeOp::Write(id, ..) | NativeOp::Truncate(id, _) => cache.step(&NativeOp::Sync(*id)),
        NativeOp::Create(_, path)
        | NativeOp::Unlink(path)
        | NativeOp::Mkdir(path)
        | NativeOp::Rmdir(path) => {
            cache.step(&NativeOp::Directory(path.parent().unwrap().to_path_buf()));
        }
        NativeOp::Rename(_, from, to) => {
            for path in [from, to] {
                cache.step(&NativeOp::Directory(path.parent().unwrap().to_path_buf()));
            }
        }
        _ => {}
    }
}

struct Judge<'a> {
    native: NativeDirectory,
    directory: PathBuf,
    history: &'a History,
    seen: BTreeMap<ImageKey, u64>,
}

pub(super) fn image_key(files: Files) -> ImageKey {
    files
        .into_iter()
        .map(|(name, mut bytes)| {
            // A zero tail is represented exactly by the length and nonzero prefix.
            let len = bytes.len();
            const ZERO: [u8; 4096] = [0; 4096];
            let retained = bytes
                .rchunks(4096)
                .enumerate()
                .find_map(|(skipped, block)| {
                    (block != &ZERO[..block.len()]).then(|| {
                        len - skipped * 4096 - block.len()
                            + block.iter().rposition(|&byte| byte != 0).unwrap()
                            + 1
                    })
                })
                .unwrap_or(0);
            bytes.truncate(retained);
            (name, len, bytes.into_boxed_slice())
        })
        .collect()
}

pub(super) fn write_image(root: &Path, key: &ImageKey) {
    for (name, len, prefix) in key {
        let path = root.join(name);
        if name.ends_with('/') {
            fs::create_dir_all(path).unwrap();
        } else {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut file = fs::File::create(path).unwrap();
            file.write_all(prefix).unwrap();
            file.set_len(*len as u64).unwrap();
        }
    }
}

impl Judge<'_> {
    fn image(&mut self, files: Files, allowed: &RangeInclusive<u64>, count: &mut Counts) {
        let key = image_key(files);
        let head = if let Some(&head) = self.seen.get(&key) {
            head
        } else {
            let temp = tempfile::tempdir_in(&self.directory).unwrap();
            write_image(temp.path(), &key);
            let mut port = device(self.native.open(temp.path(), 1024).unwrap());
            let loaded = port.load().unwrap();
            let mut collection = port.into_inner();
            let seq = collection.resume().unwrap().head;
            let expected = self
                .history
                .contents
                .get(seq as usize)
                .expect("unproposed sequence");
            assert_eq!(
                loaded,
                (expected.stored.clone(), true),
                "recovered sequence {seq}"
            );
            assert_eq!(
                collection.drafts(&self.history.draft_keys),
                expected.device_only,
                "recovered drafts at sequence {seq}"
            );
            self.seen.insert(key, seq);
            count.opens += 1;
            seq
        };
        assert!(
            allowed.contains(&head),
            "recovered sequence {head} outside {allowed:?}"
        );
    }

    fn stop(
        &mut self,
        cache: &NativeCut,
        path: &Path,
        allowed: RangeInclusive<u64>,
        count: &mut Counts,
    ) {
        let mut images = 0;
        cache.images(path, |files| {
            images += 1;
            self.image(files, &allowed, count);
        });
        assert_eq!(images, 1, "process-stop cache must have one live image");
        count.stops += 1;
    }

    fn cut(
        &mut self,
        medium: &NativeCut,
        path: &Path,
        allowed: &RangeInclusive<u64>,
        count: &mut Counts,
    ) {
        medium.images(path, |files| {
            count.cuts += 1;
            self.image(files, allowed, count);
        });
    }
}

fn run(seeds: &[u64], steps: usize) {
    run_with_change(seeds, steps, None);
}

fn run_with_change(seeds: &[u64], steps: usize, change: Option<Change>) {
    let mut count = Counts::default();
    for &seed in seeds {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("store");
        let mut medium = NativeCut::default();
        let mut cache = NativeCut::default();
        let mut native = NativeDirectory::new(PARTITION, Default::default());
        let history = record(
            &mut native,
            &path,
            (&mut medium, &mut cache),
            seed,
            steps,
            &mut count,
            change,
        );
        let mut judge = Judge {
            native: NativeDirectory::new(PARTITION, Default::default()),
            directory: temp.path().to_path_buf(),
            history: &history,
            seen: BTreeMap::new(),
        };
        for segment in &history.segments {
            for call in &segment.calls {
                judge.stop(&cache, &path, segment.before..=segment.after, &mut count);
                judge.cut(&medium, &path, &segment.before_return, &mut count);
                medium.step(call);
                keep_cache(&mut cache, call);
            }
            judge.stop(&cache, &path, segment.after..=segment.after, &mut count);
            judge.cut(&medium, &path, &segment.after_return, &mut count);
        }
        count.sampled += medium.sampled();
    }
    assert!(count.commits >= 3 * seeds.len());
    assert!(count.relaxed >= seeds.len());
    assert_eq!(count.restarts, seeds.len());
    assert!(count.stops > count.commits);
    assert!(count.cuts > count.stops);
    assert!(count.opens > count.commits);
    println!("native commits {} (relaxed {}), restarts {}, stop boundaries {}, power-cut images {} (sampled searches {}), distinct reopens {}",
        count.commits, count.relaxed, count.restarts, count.stops, count.cuts, count.sampled, count.opens);
}

#[test]
fn native_stops_and_power_cuts_recover_a_whole_allowed_image() {
    run(&[3], 3);
}

#[test]
#[should_panic(expected = "recovered sequence 0 outside 1..=1")]
fn seeded_strict_batch_passed_as_relaxed() {
    run_with_change(&[3], 3, Some(Change::StrictAsRelaxed));
}

#[test]
#[ignore = "explores longer native histories and power-cut images"]
fn native_longer_histories() {
    run(&[1, 7, 12, 15], 30);
}
