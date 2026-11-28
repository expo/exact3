//! Two images on which a reader in another process once paired the newest valid root with
//! a head written under an older one, each kept as a fixture. A recovery's root is synced
//! before its first head is written (LLP 1172.026.004.002.001 §3, steps 5 and 6); a
//! freeze's root can land unsynced beside a torn later head. On both the reader now reads
//! under the head's own root, the root slot holding the generation the head carries, and
//! returns the commits that head names (LLP 1172.026.004.002 §4). The old pairing is kept
//! as the seed `NewestRoot`, which each check refuses by name.
use super::super::*;
use super::judge_tests::{independent, synced, Seed};

const FIXTURE: &str = include_str!("recovery-window.txt");

/// An image as text: each file's name after `@`, then its bytes as hexadecimal tokens, a
/// repeated byte as `<byte>x<count>`.
pub(super) fn encode(image: &Image) -> String {
    let mut out = String::new();
    for (name, b) in image.iter().filter(|(n, _)| !n.ends_with('/')) {
        out += &format!("@{name}\n");
        let (mut i, mut tokens) = (0, Vec::new());
        while i < b.len() {
            let run = b[i..].iter().take_while(|&&x| x == b[i]).count();
            tokens.push(match run {
                1 => format!("{:02x}", b[i]),
                _ => format!("{:02x}x{run}", b[i]),
            });
            i += run;
        }
        for line in tokens.chunks(16) {
            out += &line.join(" ");
            out.push('\n');
        }
    }
    out
}

pub(crate) fn decode(text: &str) -> Image {
    let mut image = Image::new();
    for part in text.split('@').filter(|p| !p.is_empty()) {
        let (name, body) = part.split_once('\n').unwrap();
        let mut b = Vec::new();
        for token in body.split_whitespace() {
            let (byte, run) = token.split_once('x').unwrap_or((token, "1"));
            let byte = u8::from_str_radix(byte, 16).unwrap();
            b.extend(std::iter::repeat_n(byte, run.parse().unwrap()));
        }
        image.insert(name.to_owned(), b);
    }
    image
}

/// Two strict commits, a kill, and an open whose recovery stops after its root's sync, at
/// the write of that root's first head: the partition as the kill leaves it.
fn window() -> Image {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(PARTITION, Default::default()).with_draws(0x5eed);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    for n in 1..=2 {
        h.commit(&put(&[n], 50), Durability::Strict).unwrap();
    }
    drop(h);
    let slots = fs::metadata(host.active(root.path()).unwrap().join("0"))
        .unwrap()
        .ino();
    let mut rooted = false;
    *host.fault.borrow_mut() = Some(Box::new(move |op| match op {
        NativeOp::Write(id, at, _) if *id == slots && *at < 3 * UNIT => {
            rooted = true;
            None
        }
        NativeOp::Write(id, _, _) if *id == slots && rooted => Some(io::ErrorKind::Other),
        _ => None,
    }));
    assert!(
        host.open(root.path(), 1).is_err(),
        "the open stops at its first head"
    );
    let image = Tree::take(root.path()).image();
    image
        .into_iter()
        .filter(|(n, _)| !n.ends_with('/'))
        .collect()
}

/// The image is the fixture's, byte for byte; `READERS_WRITE_FIXTURE` writes it again.
#[test]
fn the_recovery_window_image_is_the_fixture() {
    let image = window();
    if std::env::var_os("READERS_WRITE_FIXTURE").is_some() {
        let path = "src/native/explore_tests/readers_tests/recovery-window.txt";
        fs::write(path, encode(&image)).unwrap();
    }
    assert!(
        decode(FIXTURE) == image,
        "the recovery window's image changed"
    );
}

/// What the three readers return on `image` under `seed`, checked against `commit`, the
/// commit the newest valid head names: the reader in another process returns exactly it,
/// the independent reader and the writer every commit the image holds, `whole`.
fn answers(image: &Image, seed: Seed, commit: u64, whole: u64, name: &str) -> Result<(), String> {
    let offline = independent(image).unwrap();
    let written = writer(image, 1).0.unwrap();
    assert_eq!(
        offline.1, whole,
        "the independent reader holds every commit"
    );
    assert_eq!(
        written, offline.0,
        "the writer holds what the independent reader does"
    );
    let read = synced(image, seed);
    println!(
        "{name}: reader in another process {:?}; independent reader commit {}; writer {} rows",
        read.as_ref().map(|r| r.1),
        offline.1,
        written.len()
    );
    match read {
        Ok((rows, c)) if c == commit && offline.0.len() >= rows.len() => Ok(()),
        other => Err(format!(
            "{name}: the reader in another process answered {:?}, not commit {commit}, the \
             one its head names",
            other.map(|r| r.1)
        )),
    }
}

/// In the recovery's window the reader reads under the anchor's head and returns commit 2,
/// both acknowledged strict commits; the seeded newest-root pairing reads the recovered
/// log, which no head names, to its header and returns commit 0.
#[test]
fn in_a_recoverys_window_a_reader_in_another_process_reads_under_its_heads_root() {
    let image = decode(FIXTURE);
    assert_eq!(answers(&image, Seed::None, 2, 2, "recovery window"), Ok(()));
    let seeded = answers(&image, Seed::NewestRoot, 2, 2, "recovery window");
    assert_eq!(
        seeded,
        Err(
            "recovery window: the reader in another process answered Ok(0), not commit 2, \
             the one its head names"
                .into()
        ),
        "the seeded pairing is refused by name"
    );
}

/// An image the cut model gives: a store under the small level size ("layout" in
/// `readers_tests`, identities from `with_draws(0x5eed)`), cut in the maintenance after the
/// first strict commit before the slots file's sync (the eighth operation that changes what
/// a cut leaves, image `c6cce3e908d1f706`). The freeze's root, generation 3, naming the
/// frozen `l2` and the live `l3` and carrying next file number 5, landed unsynced; the
/// strict commit's later head was torn; the only valid head is generation 2's first, which
/// names `l2` to its header. The reader reads under that head's root, generation 2, and
/// returns commit 0, what the head names; commit 1, acknowledged after it, is what a reader
/// may lack after a cut. The seeded pairing reads the frozen log the newer root says holds
/// commit 1 to its header and refuses the store.
#[test]
fn over_a_freezes_unsynced_root_a_reader_in_another_process_reads_the_older_head() {
    let image = decode(include_str!("freeze-window.txt"));
    assert_eq!(answers(&image, Seed::None, 0, 1, "freeze window"), Ok(()));
    let seeded = answers(&image, Seed::NewestRoot, 0, 1, "freeze window");
    assert_eq!(
        seeded,
        Err("freeze window: the reader in another process answered \
             Err(\"CannotRecover(Sequence)\"), not commit 0, the one its head names"
            .into()),
        "the seeded pairing is refused by name"
    );
}

/// An image the cut model gives in the layout history (call 17, maintenance after the ninth
/// strict commit, cut before the slots file's sync, image `f5cd955d5afea1ac`). The freeze's
/// root, generation 30 with next file number 30, landed: it names `l27`, frozen, which
/// holds commit 9 and which the freeze synced before writing that root, and `l28`, live,
/// whose header begins at commit 10. Its first head was written over the slot holding commit 9's head and torn, so the
/// one valid head is generation 37, written under root 29 while `l27` was live, and it names
/// `l27` to its header. Every run file staged and unused (`r11`, `r19`, `r23` to `r26`) is
/// empty and named by no root.
const CERTIFY: &str = include_str!("certify-window.txt");

/// The partition after an open of `image` under the layout's host with `defect` seeded,
/// killed once it returned.
fn certified(image: &Image, defect: Defect) -> Image {
    let root = materialize(image);
    let host = super::layout_host();
    host.medium.borrow_mut().defect = defect;
    drop(host.open(root.path(), 1).unwrap());
    let after = Tree::take(root.path()).image();
    after
        .into_iter()
        .filter(|(n, _)| !n.ends_with('/'))
        .collect()
}

/// The open finds no head under the selected root and certifies it: the root written again
/// and its first head, both synced. That head names the frozen log to its chain's end, so
/// the reader in another process, reading under it, returns commit 9, as the independent
/// reader does; before the open it returned commit 8, what head 37 names. The same holds
/// with the staged files removed, as a tree without staging leaves the image. The seeded
/// certification that names `l27` to head 37's end writes a head under which the frozen log
/// ends at commit 8 while the live log begins at commit 10, and the reader refuses the store.
#[test]
fn a_certification_names_its_frozen_log_to_its_chains_end() {
    let image = decode(CERTIFY);
    assert_eq!(synced(&image, Seed::None).map(|r| r.1), Ok(8));
    let whole = independent(&image).unwrap();
    assert_eq!(whole.1, 9, "the independent reader holds commit 9");
    let staged = |n: &String| n.contains("/r") && image[n].is_empty();
    let bare: Image = (image.iter())
        .filter(|(n, _)| !staged(n))
        .map(|(n, b)| (n.clone(), b.clone()))
        .collect();
    assert_eq!(image.len() - bare.len(), 6, "six staged files");
    for (name, image) in [("as cut", &image), ("without staged files", &bare)] {
        let after = certified(image, Defect::None);
        assert_eq!(synced(&after, Seed::None), Ok(whole.clone()), "{name}");
        let seeded = certified(image, Defect::FrozenAtHeadEnd);
        let refused = synced(&seeded, Seed::None);
        println!("{name}: certified, the reader in another process answers commit 9; FrozenAtHeadEnd: {refused:?}");
        assert_eq!(
            refused,
            Err("CannotRecover(Sequence)".into()),
            "{name}: seeded"
        );
    }
}

/// A store under the layout's small level size after one strict commit, and after a second
/// and maintenance to rest, whose publications retired files the first's root names: the
/// selector, then the partition directory's files at each moment.
fn moments() -> (Vec<u8>, Image, Image) {
    let host = super::layout_host();
    let root = tempfile::tempdir().unwrap();
    let mut h = host.create(root.path(), 11, 1).unwrap();
    h.commit(&put(&[1], 50), Durability::Strict).unwrap();
    let early = Tree::take(root.path()).image();
    for n in 2..=3 {
        while h.maintain().unwrap() {}
        h.commit(&put(&[n], 50), Durability::Strict).unwrap();
    }
    let late = Tree::take(root.path()).image();
    let (selector, early) = super::super::super::cuts_tests::selected(&early).unwrap();
    let (_, late) = super::super::super::cuts_tests::selected(&late).unwrap();
    (selector, early, late)
}

/// The reader over `moments` in turn, then the last for ever: its answer and how many reads
/// it made.
fn moving(attempts: usize, reads: &[&Image]) -> (Outcome, usize) {
    let (selector, mut made) = (moments().0, 0);
    let now = || {
        made += 1;
        assert!(made <= 64, "the reader read 64 times");
        reads[(made - 1).min(reads.len() - 1)].clone()
    };
    let read = exact_store_reader::read_native_moving(PARTITION, &selector, attempts, now);
    (read, made)
}

/// A reader that took its head before the writer's publications retired a file that head's
/// root names finds the file missing, reads the newer head and returns what it names; on a
/// still image whose file is gone it refuses after three reads; under a writer that moves
/// at every read it stops at its bound. The seeded reader that does not retry refuses the
/// first, and the seeded reader without a bound reads until the test stops it.
#[test]
fn a_reader_in_another_process_retries_with_a_newer_head_and_stops() {
    let (selector, early, late) = moments();
    let attempts = exact_store_reader::NATIVE_READ_ATTEMPTS;
    let whole = exact_store_reader::read_native_synced(PARTITION, &selector, &late);
    let Outcome::Store(s) = &whole else {
        panic!("the late image reads: {whole:?}")
    };
    assert_eq!(s.last_commit, 3, "the late head names every commit");
    let missing = Outcome::CannotRecover(exact_store_reader::Rule::Missing);
    // The early head's root names files the late image no longer holds.
    let torn = exact_store_reader::read_native_synced(PARTITION, &selector, &{
        let mut view = late.clone();
        view.insert("0".into(), early["0"].clone());
        view
    });
    assert_eq!(torn, missing, "the early head's files are gone");
    assert_eq!(moving(attempts, &[&early, &late]), (whole.clone(), 4));
    let seeded = moving(1, &[&early, &late]);
    assert_eq!(
        seeded,
        (missing.clone(), 2),
        "the seeded reader does not retry"
    );
    let mut gone = late.clone();
    gone.retain(|name, _| !name.starts_with('l'));
    assert_eq!(moving(attempts, &[&gone]), (missing.clone(), 3));
    // Each attempt opens the files of the other moment, and its second read of the slots
    // finds that moment's head.
    let mut alternating = vec![&late, &late, &early, &early].repeat(20);
    alternating.insert(0, &early);
    let (read, reads) = moving(attempts, &alternating);
    assert_eq!(
        (read, reads),
        (missing, 2 * attempts),
        "the bound ends the retries"
    );
    let unbounded = std::panic::catch_unwind(|| moving(usize::MAX, &alternating));
    assert!(
        unbounded.is_err(),
        "the seeded reader without a bound is stopped by the test"
    );
}
