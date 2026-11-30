//! The cut model's two additions: a durable empty directory stays in a restart image, and a
//! unit written in place persists sector by sector. Two histories are cut before each file
//! operation and after the last, and every image is opened by both decoders.
use super::*;
use exact_store_faults::masks;

#[derive(Clone, Copy)]
enum Call {
    Strict(u8, usize),
    Relaxed(u8, usize),
    Maintain,
}

/// Bytes written to a unit's start that the model masks, by what they are.
/// `group` holds the log bytes written since the last unit-start write: a copy repeats them.
fn target(
    roles: &mut Roles,
    root: &Path,
    op: &NativeOp,
    group: &mut Vec<u8>,
) -> Option<&'static str> {
    let class = roles.class(root, op);
    let NativeOp::Write(_, at, b) = op else {
        return None;
    };
    let log = matches!(class.as_str(), "write log" | "write staged") && *at != 0;
    let start = at % UNIT == 0;
    let copy = log && start && b == group;
    if log && start {
        group.clear();
    }
    if log && !copy {
        group.extend(b);
    }
    if !start || b.len().min(UNIT).div_ceil(512) < 2 {
        return None;
    }
    Some(match class.as_str() {
        "write root" | "write head" => "a slot",
        "write log" | "write staged" if *at == 0 => "a log's first unit",
        _ if copy => "its copy",
        _ if log => "a group's first unit",
        _ => "another file's unit",
    })
}

/// Cuts a history before each of its file operations and after the last; returns the
/// violations, the images judged, and the masks explored by what they mask.
fn explore(
    options: Options,
    calls: &[Call],
    sample: u64,
) -> (
    Vec<(&'static str, String)>,
    usize,
    BTreeMap<&'static str, usize>,
) {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(PARTITION, options);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let tree = Tree::take(root.path());
    let mut m = tree.model();
    host.events.take();
    let (mut promised, mut submitted) = (BTreeMap::new(), BTreeMap::new());
    let (mut violations, mut judged, mut counts) = (Vec::new(), BTreeSet::new(), BTreeMap::new());
    let mut cache = BTreeMap::new();
    let (mut roles, mut copy) = (Roles::of(&tree), Vec::new());
    let mut judge = |m: &NativeCut,
                     promised: &BTreeMap<Vec<u8>, Vec<u8>>,
                     submitted: &BTreeMap<Vec<u8>, Vec<u8>>,
                     violations: &mut Vec<_>| {
        m.images(root.path(), |image| {
            let d = digest(&image);
            judged.insert(d);
            // The writer opens one image in `sample`; the reader reads every one.
            let (read, written) = cache
                .entry(d)
                .or_insert_with(|| {
                    let read = reader(&image);
                    let written = if d % sample == 0 {
                        writer(&image, 100).0
                    } else {
                        read.clone().map(|r| r.0)
                    };
                    (read, written)
                })
                .clone();
            let rows: BTreeMap<_, _> = match (read, written) {
                (Ok((r, _)), Ok(w)) if r == w => w.into_iter().collect(),
                (Ok(_), Ok(_)) => {
                    return violations.push((
                        "cut-disagree",
                        "the decoders recovered different rows".into(),
                    ))
                }
                (r, w) => {
                    return violations.push((
                        "cut-refused",
                        format!("reader {:?}, writer {:?}", r.err(), w.err()),
                    ))
                }
            };
            if let Some((k, _)) = promised.iter().find(|(k, v)| rows.get(*k) != Some(*v)) {
                violations.push((
                    "acknowledged-lost",
                    format!("row {k:?} is missing after a cut"),
                ));
            }
            if let Some((k, _)) = rows.iter().find(|(k, v)| submitted.get(*k) != Some(*v)) {
                violations.push(("unsubmitted-row", format!("row {k:?} was never submitted")));
            }
        });
    };
    for &c in calls {
        match c {
            Call::Strict(k, n) | Call::Relaxed(k, n) => {
                let mode = if matches!(c, Call::Strict(..)) {
                    Durability::Strict
                } else {
                    Durability::Relaxed
                };
                submitted.insert(vec![k], value(&[k], n));
                h.commit(&put(&[k], n), mode).unwrap();
            }
            Call::Maintain => while h.maintain().unwrap() {},
        }
        // Each cut during the call keeps what earlier replies promised.
        for op in host.events.take() {
            judge(&m, &promised, &submitted, &mut violations);
            if let Some(what) = target(&mut roles, root.path(), &op, &mut copy) {
                let NativeOp::Write(_, _, b) = &op else {
                    unreachable!()
                };
                *counts.entry(what).or_insert(0) += masks(b.len().min(UNIT).div_ceil(512)).len();
            }
            m.step(&op);
        }
        if matches!(c, Call::Strict(..)) {
            promised.extend(all_rows(&h).unwrap());
        }
    }
    judge(&m, &promised, &submitted, &mut violations);
    counts.insert("mask images", m.masked());
    drop(h);
    (violations, judged.len(), counts)
}

fn histories() -> Vec<(&'static str, Options, Vec<Call>)> {
    let maintained = Options {
        freeze_bytes: 1,
        slice_bytes: 4096,
        ..Default::default()
    };
    vec![
        (
            "groups",
            Options::default(),
            vec![
                Call::Strict(1, 3000),
                Call::Relaxed(2, 3000),
                Call::Strict(3, 600),
            ],
        ),
        (
            "maintain",
            maintained,
            vec![Call::Strict(1, 3000), Call::Maintain, Call::Strict(2, 3000)],
        ),
    ]
}

fn everything(
    histories: &[(&'static str, Options, Vec<Call>)],
    sample: u64,
) -> (Vec<Violation>, String) {
    let mut found = Vec::new();
    let mut summary = String::new();
    // Each history is cut on its own thread; results keep the histories' order.
    let results: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = histories
            .iter()
            .map(|(name, options, calls)| {
                scope.spawn(move || {
                    let t = std::time::Instant::now();
                    (*name, explore(*options, calls, sample), t.elapsed())
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    for (name, (violations, images, counts), elapsed) in results {
        summary += &format!("{name}: {images} distinct images, masks {counts:?} in {elapsed:?}\n");
        for (law, detail) in violations {
            found.push(Violation {
                instrument: "cuts",
                law,
                group: (*name).into(),
                reproduction: format!("{name} history"),
                detail,
            });
        }
    }
    (grouped(found), summary)
}

#[test]
#[ignore = "hourly: every cut of two histories, with directories and sector masks"]
fn hourly_sector_masks_and_directories_keep_the_promised_prefix() {
    let (found, summary) = everything(&histories(), 1);
    println!("{summary}");
    let failures = compare("cuts", &found, &|_| true);
    assert!(failures.is_empty(), "{found:#?}\n{}", failures.join("\n"));
}

/// The images after a directory's creation and its parent's sync hold the directory.
fn directories_kept(images: &dyn Fn(&NativeCut, &Path) -> Vec<Image>) -> Result<usize, String> {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(PARTITION, Default::default());
    let mut m = Tree::take(root.path()).model();
    let dir = root.path().join("p");
    drop(host.create(&dir, 11, 1).unwrap());
    let events = host.events.take();
    let published = events
        .iter()
        .position(|op| match op {
            NativeOp::Mkdir(path) | NativeOp::Rename(_, _, path) => path == &dir,
            _ => false,
        })
        .ok_or("creation never publishes the partition directory name")?;
    let name = dir.file_name().unwrap().to_str().unwrap().to_owned() + "/";
    let synced = published
        + events[published..]
            .iter()
            .position(
                |op| matches!(op, NativeOp::Directory(p) if Some(p.as_path()) == dir.parent()),
            )
            .ok_or("the parent is never synced")?;
    for op in &events[..=synced] {
        m.step(op);
    }
    let after = images(&m, root.path());
    if !after.iter().all(|i| i.contains_key(&name)) {
        return Err(format!(
            "a cut after {name} and its parent's sync forgot the directory"
        ));
    }
    Ok(after.len())
}

/// The model keeps a synced empty directory; a seeded model that drops directories from
/// its images, as the model did before, is refused.
#[test]
fn a_synced_directory_survives_a_cut_and_a_forgetful_model_is_refused() {
    let all = |m: &NativeCut, root: &Path| {
        let mut out = Vec::new();
        m.images(root, |i| out.push(i));
        out
    };
    let forgetful = |m: &NativeCut, root: &Path| {
        let mut out = Vec::new();
        m.images(root, |mut i| {
            i.retain(|k, _| !k.ends_with('/'));
            out.push(i)
        });
        out
    };
    let kept = directories_kept(&all).unwrap();
    let refused = directories_kept(&forgetful).unwrap_err();
    assert!(refused.contains("forgot the directory"), "{refused}");
    println!("{kept} images kept the directory; seed: {refused}");
}

/// The gate's subset: one strict group of six sectors and its copy, cut through masks.
#[test]
fn sector_masks_of_one_group_keep_the_promised_prefix() {
    let (found, summary) = everything(
        &[("one-group", Options::default(), vec![Call::Strict(1, 3000)])],
        64,
    );
    println!("{summary}");
    let failures = compare("cuts", &found, &|p| p.group == "one-group");
    assert!(failures.is_empty(), "{found:#?}\n{}", failures.join("\n"));
}
