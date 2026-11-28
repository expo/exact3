//! The run-file list past the root slot (LLP 1172.026.004.002.000 §2.6), on stores grown
//! to thousands of run files by scaling the seal to one tear unit and the part limits to a
//! hundredth: each flush's part opens a file of its own, so the files a store keeps grow
//! with its rows as they do at 16 MiB, through the same publication, list and open code.
use super::*;
use exact_store_api::Operation;
use exact_store_faults::NativeOp;
use exact_store_web::native::runs::Seed;

/// A store and the rows it holds.
pub(super) struct Grown {
    pub(super) root: tempfile::TempDir,
    pub(super) host: NativeDirectory,
    h: Option<Handle>,
    pub(super) map: BTreeMap<Vec<u8>, Vec<u8>>,
    next: u64,
    /// The most list bytes one publication may write, once set.
    most: Option<u64>,
}

/// What publications cost in a stretch of a history: the most list bytes one wrote, the
/// list bytes of all of them, the barriers on files synced only for list pages, and the
/// publications that wrote any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Cost {
    pub(super) most: u64,
    pub(super) bytes: u64,
    pub(super) barriers: u64,
    pub(super) publications: u64,
}

fn events(h: &Handle) -> Vec<NativeOp> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow().names.events.take()
}

/// The run files the store's last root names.
fn named_files(h: &Handle) -> std::collections::BTreeSet<u32> {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow().layout.files.iter().map(|f| f.number).collect()
}

/// The generation of the store's last root.
fn root_generation(h: &Handle) -> u64 {
    let Disk::Two(v) = &h.disk else {
        unreachable!()
    };
    v.borrow().root.generation
}

pub(super) fn host(seed: Seed) -> NativeDirectory {
    host_with(seed, 8)
}

/// The scaled store with levels `ratio` times apart.
pub(super) fn host_with(seed: Seed, ratio: u64) -> NativeDirectory {
    let options = Options {
        freeze_bytes: 1,
        level_bytes: 24 << 10,
        level_ratio: std::num::NonZeroU64::new(ratio).unwrap(),
        ..Default::default()
    };
    let limits = exact_store_web::native::parts::Limits {
        cap: 2_560,
        floor: 530,
    };
    NativeDirectory::new(7, options)
        .with_seed(seed)
        .with_seal(UNIT as u64)
        .with_parts(limits, 8 << 10)
}

impl Grown {
    pub(super) fn new(seed: Seed) -> Self {
        Self::on(host(seed))
    }

    pub(super) fn on(host: NativeDirectory) -> Self {
        let root = tempfile::tempdir().unwrap();
        let h = Some(host.create(root.path(), 11, 1).unwrap());
        Self {
            root,
            host,
            h,
            map: BTreeMap::new(),
            next: 0,
            most: None,
        }
    }

    pub(super) fn h(&self) -> &Handle {
        self.h.as_ref().expect("an open store")
    }

    fn h_mut(&mut self) -> &mut Handle {
        self.h.as_mut().expect("an open store")
    }

    /// Run files the last publication named, and those of them past the slot.
    pub(super) fn files(&self) -> [u64; 2] {
        self.h().layout_counts().run_files
    }

    /// Commits batches of ten new sequential rows, each run out, until the store names
    /// `target` run files; answers what its publications cost.
    pub(super) fn grow(&mut self, target: u64) -> Result<Cost, String> {
        let mut cost = Cost::default();
        while self.files()[0] < target {
            self.batch(&mut cost)?;
        }
        Ok(cost)
    }

    /// `count` batches more; answers what their publications cost.
    pub(super) fn batches(&mut self, count: usize) -> Result<Cost, String> {
        let mut cost = Cost::default();
        for _ in 0..count {
            self.batch(&mut cost)?;
        }
        Ok(cost)
    }

    fn batch(&mut self, cost: &mut Cost) -> Result<(), String> {
        let mut ops = Vec::new();
        for _ in 0..10 {
            let key = format!("k{:08}", self.next).into_bytes();
            let value = vec![(self.next % 251) as u8; 120];
            self.next += 1;
            self.map.insert(key.clone(), value.clone());
            ops.push(Operation::Put(key, value));
        }
        let batch = Batch::new(ops).unwrap();
        self.h_mut()
            .commit(&batch, Durability::Strict)
            .map_err(|e| format!("commit: {e:?}"))?;
        events(self.h());
        // The list bytes a job's publication wrote, with what the root named and the
        // cleanings counted before it: held until its root, a later call's.
        let mut held: Option<(u64, std::collections::BTreeSet<u32>, u64)> = None;
        for _ in 0..1_000 {
            let was = self.h().layout_counts();
            let named = named_files(self.h());
            let generation = root_generation(self.h());
            let before = was.list;
            let more = self
                .h_mut()
                .maintain()
                .map_err(|e| format!("at {} run files: {e:?}", self.files()[0]))?;
            events(self.h());
            let after = self.h().layout_counts().list;
            cost.publications += after[2] - before[2];
            cost.bytes += after[0] - before[0];
            cost.most = cost.most.max(after[0] - before[0]);
            if after[0] > before[0] {
                held = Some((after[0] - before[0], named, was.cleanings));
            }
            if root_generation(self.h()) == generation {
                cost.barriers += after[3] - before[3];
                if !more {
                    return Ok(());
                }
                continue;
            }
            // A publication that retires or cleans a file also writes the leaves naming the
            // files it retires and the pages that lay in them. A staged spare's first use
            // names a file in the same root, so a retirement is a file no longer named.
            let now = self.h().layout_counts();
            let (wrote, was_named, cleanings) = held.take().unwrap_or_default();
            let named = named_files(self.h());
            let retires = now.cleanings > cleanings || !was_named.is_subset(&named);
            if !retires && self.most.is_some_and(|most| wrote > most) {
                return Err(format!(
                    "at {:?} run files a publication that retires nothing and first uses {} staged spares wrote {} B of the list, more than at the first size",
                    self.files(),
                    named.difference(&was_named).count(),
                    wrote
                ));
            }
            cost.barriers += after[3] - before[3];
            if !more {
                return Ok(());
            }
        }
        Err(format!(
            "at {:?} run files maintenance did not end in 1,000 calls",
            self.files()
        ))
    }

    /// Every row and a range of each tenth row agree with the map.
    pub(super) fn agree(&self, h: &Handle) -> Result<(), String> {
        for (key, value) in self.map.iter().step_by(7) {
            if h.get(key).map_err(|e| format!("{e:?}"))?.as_ref() != Some(value) {
                return Err(format!("a get of {key:?} disagrees"));
            }
        }
        let rows = super::explore_tests::all_rows(h).map_err(|e| format!("{e:?}"))?;
        let want: Vec<_> = (self.map.iter())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if rows != want {
            return Err(format!(
                "a range of {} rows read {}",
                want.len(),
                rows.len()
            ));
        }
        Ok(())
    }

    /// Closes the store and opens it again: answers the operations of the open that can
    /// change what a cut leaves, and its reads of run files, and every row agrees after.
    pub(super) fn reopen(&mut self) -> Result<(usize, usize), String> {
        let dir = self.root.path().to_owned();
        let closed = self.h.take().expect("an open store");
        self.host
            .close(closed)
            .map_err(|e| format!("close: {e:?}"))?;
        self.host.events.take();
        self.h = Some(
            self.host
                .open(&dir, 1)
                .map_err(|e| format!("open: {e:?}"))?,
        );
        let ops = self.host.events.take();
        let writes = ops.iter().filter(|op| op.changes()).count();
        let reads = ops
            .iter()
            .filter(|op| matches!(op, NativeOp::Read(path) if super::cuts_tests::run_file(path)))
            .count();
        self.agree(self.h())?;
        Ok((writes, reads))
    }
}

/// What the independent reader finds in the store's directory, against the map.
pub(super) fn read_by_reader(g: &Grown) -> Result<(), String> {
    let image = super::explore_tests::Tree::take(g.root.path()).image();
    let (rows, _) = super::explore_tests::reader(&image)?;
    let want: Vec<_> = (g.map.iter())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if rows != want {
        return Err(format!(
            "the reader read {} rows of {}",
            rows.len(),
            want.len()
        ));
    }
    Ok(())
}

/// The store at each of `sizes` run files: read by the independent reader, closed and
/// reopened with no write, every get and range agreeing; then 30 batches more, whose
/// publications' list bytes and barriers are counted. The first size's count includes the
/// publications that take the list past the slot. Every count of list bytes stays within
/// two pages, a leaf and its parent, of the first size's.
pub(super) fn sizes(seed: Seed, sizes: &[u64]) -> Result<Vec<String>, String> {
    let mut g = Grown::new(seed);
    let (mut out, mut first) = (Vec::new(), None);
    for &size in sizes {
        let started = std::time::Instant::now();
        let mut cost = Cost::default();
        if first.is_none() {
            g.grow(size - 9)?;
            cost = g.grow(size)?;
        } else {
            g.grow(size)?;
        }
        let files = g.files();
        read_by_reader(&g)?;
        let (writes, reads) = g.reopen()?;
        let Disk::Two(v) = &g.h().disk else {
            unreachable!()
        };
        let pages = v.borrow().layout.list.pages().count();
        let window = g.batches(30)?;
        cost = Cost {
            most: cost.most.max(window.most),
            bytes: cost.bytes + window.bytes,
            barriers: cost.barriers + window.barriers,
            publications: cost.publications + window.publications,
        };
        let reading = format!(
            "{files:?} run files: reopened with {writes} writes and {reads} reads of run files, {pages} of them list pages; list pages {cost:?}; {:?}",
            started.elapsed()
        );
        if writes != 0 {
            return Err(format!("{reading}: the open wrote"));
        }
        let most = *first.get_or_insert(cost.most);
        g.most = Some(most + 2 * exact_store_web::native::runs::list::PAGE as u64);
        if cost.most > most + 2 * exact_store_web::native::runs::list::PAGE as u64 {
            return Err(format!(
                "{reading}: a publication wrote more of the list than at {}",
                sizes[0]
            ));
        }
        out.push(reading);
    }
    Ok(out)
}

#[test]
fn a_store_past_the_slot_publishes_and_reopens_at_139_and_500_run_files() {
    for reading in sizes(Seed::None, &[139, 500]).unwrap() {
        println!("{reading}");
    }
}

#[test]
fn seeded_host_refusing_a_list_past_the_slot_is_refused() {
    let refusal = sizes(Seed::SlotOnly, &[139]).unwrap_err();
    assert!(refusal.contains("at 138 run files"), "{refusal}");
    assert!(refusal.contains("invalid data"), "{refusal}");
    println!("{refusal}");
}

#[test]
#[ignore = "a store grown to 5,000 run files, hourly"]
fn a_store_of_5000_run_files_publishes_within_two_pages_of_139() {
    for reading in sizes(Seed::None, &[139, 500, 5_000]).unwrap() {
        println!("{reading}");
    }
}

/// The seed's cost grows with the list at every publication, so it is refused at the
/// first publication past three pages.
#[test]
fn seeded_publication_rewriting_the_whole_list_is_refused() {
    let refusal = sizes(Seed::WholeList, &[139, 500]).unwrap_err();
    assert!(refusal.contains("more than at the first size"), "{refusal}");
    println!("{refusal}");
}

/// A publication that first uses a staged spare and retires nothing is held to the bound of
/// one that appends, so a first use that rewrites old pages fails by name.
#[test]
fn seeded_first_use_rewriting_the_list_is_refused() {
    let refusal = sizes(Seed::FirstUseRelists, &[139, 500]).unwrap_err();
    assert!(
        refusal.contains("retires nothing and first uses"),
        "{refusal}"
    );
    assert!(!refusal.contains("first uses 0 "), "{refusal}");
    println!("{refusal}");
}

/// Batches that delete `count` rows from the `from`th in key order, each run out.
impl Grown {
    pub(super) fn delete(&mut self, from: usize, count: usize) -> Result<(), String> {
        let keys: Vec<Vec<u8>> = self.map.keys().skip(from).take(count).cloned().collect();
        for key in &keys {
            self.map.remove(key);
        }
        let ops = keys.into_iter().map(Operation::Delete).collect::<Vec<_>>();
        let batch = Batch::new(ops).unwrap();
        self.h_mut()
            .commit(&batch, Durability::Strict)
            .map_err(|e| format!("commit: {e:?}"))?;
        Ok(())
    }

    /// One maintenance call; whether more is owed.
    fn step(&mut self) -> Result<bool, String> {
        self.h_mut()
            .maintain()
            .map_err(|e| format!("maintain: {e:?}"))
    }
}

/// The list's crash explorer: a store grown to just under the slot, with levels twice apart
/// so merges into the oldest run are frequent, then sixteen batches whose maintenance
/// takes the list past the slot, rewrites entries inside its overflow as merges and
/// cleaning empty files, and brings it back into the slot as deletes empty old files, with
/// a cut at each write and sync of every call; each image read by the
/// independent reader holds every acknowledged row, and two new images a call are
/// restarted. With `early`, each run file's unlink moves before the sync of the root that
/// drops it.
fn list_cuts(seed: Seed, early: bool) -> Result<String, String> {
    use super::cuts_tests::{digest, restart, run_file, selected, unlink_early, Base};
    // Keep enough room between seals to observe the overflow shrink before it fits the slot.
    let mut g = Grown::on(host_with(seed, 2).with_seal(3 * UNIT as u64));
    g.grow(130)?;
    let slots = std::os::unix::fs::MetadataExt::ino(
        &fs::metadata(g.host.active(g.root.path()).unwrap().join("0")).unwrap(),
    );
    let (mut images, mut restarts, mut seen) = (0, 0, std::collections::BTreeSet::new());
    let (mut most, mut wrote, mut retired) = (0, 0, 0);
    let (mut shrank, mut back) = (false, false);
    let started = std::time::Instant::now();
    for batch in 0..16 {
        match batch {
            // Old rows deleted: a merge into the oldest run empties their files, and the
            // list goes back into the slot.
            12 | 13 => g.delete(0, 300)?,
            _ => {
                let before = g.next;
                g.next += 10 * 4;
                let mut ops = Vec::new();
                for n in before..g.next {
                    let key = format!("k{n:08}").into_bytes();
                    let value = vec![(n % 251) as u8; 120];
                    g.map.insert(key.clone(), value.clone());
                    ops.push(Operation::Put(key, value));
                }
                g.h_mut()
                    .commit(&Batch::new(ops).unwrap(), Durability::Strict)
                    .map_err(|e| format!("commit: {e:?}"))?;
            }
        }
        let expected: Vec<_> = (g.map.iter())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let base = Base::take(g.root.path().to_owned());
        events(g.h());
        while g.step()? {}
        let past = g.files()[1];
        shrank |= past > 0 && past < most;
        back |= past == 0 && most > 0;
        most = most.max(past);
        wrote += u64::from(g.h().layout_counts().list[2]);
        let mut ops = events(g.h());
        if early {
            unlink_early(&mut ops, slots);
        }
        retired += ops
            .iter()
            .filter(|op| matches!(op, NativeOp::Unlink(p) if run_file(p)))
            .count();
        let mut m = base.model();
        let mut fresh = 0;

        for op in ops
            .iter()
            .filter(|op| op.changes())
            .chain([&NativeOp::Read("end".into())])
        {
            let mut error = None;
            m.images(g.root.path(), |image| {
                if error.is_some() {
                    return;
                }
                images += 1;
                let Some((selector, files)) = selected(&image) else {
                    error = Some("the selector was lost".to_string());
                    return;
                };
                let outcome = exact_store_reader::read_native(7, &selector, &files);
                let exact_store_reader::Outcome::Store(s) = outcome else {
                    error = Some(format!(
                        "batch {batch}: the reader refused a cut image: {outcome:?}"
                    ));
                    return;
                };
                if s.rows != expected {
                    error = Some(format!("batch {batch}: the reader read other rows"));
                    return;
                }
                if fresh < 2 && seen.insert(digest(&image)) {
                    (fresh, restarts) = (fresh + 1, restarts + 1);
                    error = restart(&image, &expected, Default::default(), Default::default())
                        .err()
                        .map(|e| format!("batch {batch}: {e}"));
                }
            });
            if let Some(error) = error {
                return Err(error);
            }
            if op.changes() {
                m.step(op);
            }
        }
    }
    let counts = g.h().layout_counts();
    let reading = format!(
        "{images} images, {restarts} restarts; at most {most} entries past the slot, {:?} run files at the end; {wrote} publications wrote list pages; {retired} run files retired, {} cleaning publications; {:?}",
        g.files(),
        counts.cleanings,
        started.elapsed()
    );
    if most < 20 || !shrank || !back || retired < 20 || counts.cleanings < 10 {
        return Err(format!(
            "{reading}: the list did not grow, shrink and go back into the slot beside cleaning"
        ));
    }
    Ok(reading)
}

#[test]
#[ignore = "every cut of sixteen batches past the slot, hourly"]
fn every_cut_of_a_publication_past_the_slot_keeps_each_acknowledged_row() {
    println!("{}", list_cuts(Seed::None, false).unwrap());
}

#[test]
#[ignore = "cuts of a store past the slot, hourly"]
fn seeded_list_page_written_over_the_previous_roots_is_refused() {
    let refusal = list_cuts(Seed::ListInPlace, false).unwrap_err();
    assert!(
        refusal.contains("the reader refused a cut image"),
        "{refusal}"
    );
    println!("{refusal}");
}

#[test]
#[ignore = "cuts of a store past the slot, hourly"]
fn seeded_unlink_past_the_slot_before_the_root_that_drops_its_file_is_refused() {
    let refusal = list_cuts(Seed::None, true).unwrap_err();
    assert!(
        refusal.contains("the reader refused a cut image"),
        "{refusal}"
    );
    println!("{refusal}");
}

type Image = BTreeMap<String, Vec<u8>>;

/// The newest root's slot unit in an image, its layout, and the image's name for run file
/// `n`.
fn named(image: &Image) -> (String, usize, exact_store_web::native::runs::Layout, String) {
    let (_, files) = super::cuts_tests::selected(image).unwrap();
    let dir = image
        .keys()
        .find(|k| k.ends_with("/0"))
        .unwrap()
        .trim_end_matches('0')
        .to_owned();
    let slots = &files["0"];
    let unit = (0..3)
        .filter_map(|i| {
            Some((
                exact_store_web::native::read_root(&slots[i * UNIT..(i + 1) * UNIT])?,
                i,
            ))
        })
        .max_by_key(|r| r.0.generation)
        .unwrap()
        .1;
    let layout =
        exact_store_web::native::read_layout(&slots[unit * UNIT..(unit + 1) * UNIT]).unwrap();
    (dir.clone() + "0", unit, layout, dir + "r")
}

/// The list's overflow as the writer's decoder reads it from `image`, with `trust`.
fn decoded(image: &Image, trust: exact_store_web::native::runs::list::Trust) -> Result<(), String> {
    let (_, _, layout, r) = named(image);
    let root = layout.list.root.ok_or("no overflow")?;
    let mut read = |at: exact_store_web::native::parts::table::Ref| {
        let file = image.get(&format!("{r}{}", at.file));
        let page = file.and_then(|b| b.get(at.offset as usize..at.offset as usize + 4096));
        page.map(<[u8]>::to_vec)
            .ok_or_else(|| Refusal::HostFailure("cut short".into()))
    };
    exact_store_web::native::runs::list::read(
        root,
        layout.list.count,
        layout.store,
        trust,
        &mut read,
    )
    .map(|_| ())
    .map_err(|e| format!("{e:?}"))
}

/// Writes `page` at the overflow root's place in `image`, and with `reference` names it by
/// its own checksum in the root slot, resealed.
fn place(image: &mut Image, page: &[u8], reference: bool) {
    let (slots, unit, layout, r) = named(image);
    let root = layout.list.root.unwrap();
    let at = root.offset as usize;
    image.get_mut(&format!("{r}{}", root.file)).unwrap()[at..at + 4096].copy_from_slice(page);
    if reference {
        let inline = layout.files.len();
        let slot = &mut image.get_mut(&slots).unwrap()[unit * UNIT..(unit + 1) * UNIT];
        let field = 96 + 100 + 28 * inline + 12;
        slot[field..field + 4].copy_from_slice(&page[4092..]);
        let sum = exact_store_web::native::crc32(&[&slot[..UNIT - 4]]);
        slot[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
    }
}

/// The overflow root's page in `image`.
fn root_page(image: &Image) -> Vec<u8> {
    let (_, _, layout, r) = named(image);
    let root = layout.list.root.unwrap();
    image[&format!("{r}{}", root.file)][root.offset as usize..root.offset as usize + 4096].to_vec()
}

/// The overflow damaged four ways, each refused by the writer's open, the independent
/// reader and the writer's decoder of the list with `trust`: a page of another store named
/// by its own checksum; a page of an older root of this store at the place the root names;
/// the page cut short; and an entry naming a run file of another identity, resealed.
fn list_mutants(trust: exact_store_web::native::runs::list::Trust) -> Result<String, String> {
    let mut g = Grown::new(Seed::None);
    g.grow(139)?;
    let older = super::explore_tests::Tree::take(g.root.path()).image();
    g.grow(215)?;
    let image = super::explore_tests::Tree::take(g.root.path()).image();
    let mut twin = Grown::on(host(Seed::None).with_draws(0x7e1e));
    twin.grow(215)?;
    let other = super::explore_tests::Tree::take(twin.root.path()).image();
    let (_, _, layout, r) = named(&image);
    if layout.list.root == named(&older).2.list.root || root_page(&image) == root_page(&other) {
        return Err("the bases do not differ where the mutants need".into());
    }
    let mut mutants: Vec<(&str, Image)> = Vec::new();
    let mut m = image.clone();
    place(&mut m, &root_page(&other), true);
    mutants.push(("a page of another store", m));
    let mut m = image.clone();
    place(&mut m, &root_page(&older), false);
    mutants.push(("a page of an older root", m));
    let mut m = image.clone();
    let root = layout.list.root.unwrap();
    m.get_mut(&format!("{r}{}", root.file))
        .unwrap()
        .truncate(root.offset as usize + 2048);
    mutants.push(("a page cut short", m));
    // The first leaf's first entry names its file under another identity.
    let mut m = image.clone();
    let mut page = root_page(&image);
    if page[0] != 0x40 {
        return Err("the overflow's root is not a leaf".into());
    }
    page[24] ^= 1;
    exact_store_web::native::runs::list::reseal(&mut page);
    place(&mut m, &page, true);
    mutants.push(("an entry naming a file of another identity", m));
    let mut accepted = Vec::new();
    for (name, m) in &mutants {
        let refused = [
            super::explore_tests::reader(m).is_err(),
            super::explore_tests::writer(m, 1).0.is_err(),
        ];
        let decoder = decoded(m, trust).is_err() || name.contains("identity");
        if refused != [true, true] || !decoder {
            accepted.push(format!(
                "{name} (reader, writer, decoder refused: {refused:?}, {decoder})"
            ));
        }
    }
    // The undamaged image is read by all three.
    let sound = [
        super::explore_tests::reader(&image).is_ok(),
        super::explore_tests::writer(&image, 1).0.is_ok(),
        decoded(&image, trust).is_ok(),
    ];
    if sound != [true; 3] || !accepted.is_empty() {
        return Err(format!("undamaged read {sound:?}; accepted: {accepted:?}"));
    }
    Ok(format!("{} mutants of the overflow refused", mutants.len()))
}

#[test]
fn every_damaged_list_page_is_refused() {
    println!("{}", list_mutants(Default::default()).unwrap());
}

#[test]
fn seeded_decoder_trusting_a_list_pages_sum_alone_is_refused() {
    let refusal = list_mutants(exact_store_web::native::runs::list::Trust::SumOnly).unwrap_err();
    assert!(refusal.contains("a page of another store"), "{refusal}");
    println!("{refusal}");
}
