//! The image mutator: valid stores the host wrote, damaged by structure (a unit, frame,
//! slot or header from another valid image or moved, trailing bytes inside a resealed
//! frame, a field at zero, one or its maximum, a file cut short, a name added, missing
//! or made a directory), each opened by the writer and the independent reader.
use super::*;
use exact_store_web::native::{read_head, read_root, read_selector};

/// A valid store, an earlier image of it, the same history in another partition, and
/// every row its partition acknowledged.
struct Base {
    name: &'static str,
    image: Image,
    earlier: Image,
    donor: Image,
    rows: BTreeMap<Vec<u8>, Vec<u8>>,
}

#[derive(Clone, Copy)]
enum Commit {
    Strict(u8, usize),
    Relaxed(u8, usize),
    /// One maintenance slice.
    Slice,
}
use Commit::*;

/// Writes a history to `partition`, with keys offset by `shift`; returns the tree after
/// its first commit, the final tree and the rows.
fn write(
    partition: u128,
    shift: u8,
    options: Options,
    steps: &[Commit],
) -> (Image, Image, BTreeMap<Vec<u8>, Vec<u8>>) {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(partition, options);
    let mut h = host.create(root.path(), 11, 1).unwrap();
    let (mut earlier, mut rows) = (None, BTreeMap::new());
    for &s in steps {
        let (key, size, mode) = match s {
            Strict(k, n) => (k, n, Durability::Strict),
            Relaxed(k, n) => (k, n, Durability::Relaxed),
            Slice => {
                h.maintain().unwrap();
                continue;
            }
        };
        let key = [key + shift];
        h.commit(&put(&key, size), mode).unwrap();
        rows.insert(key.to_vec(), value(&key, size));
        earlier.get_or_insert_with(|| Tree::take(root.path()).image());
    }
    host.close(h).unwrap();
    (earlier.unwrap(), Tree::take(root.path()).image(), rows)
}

/// The bases whose name `keep` accepts.
fn bases(keep: &dyn Fn(&str) -> bool) -> Vec<Base> {
    let maintained = Options {
        freeze_bytes: 1,
        slice_bytes: 4096,
        ..Default::default()
    };
    let histories: [(&str, Options, Vec<Commit>); 3] = [
        (
            "groups",
            Options::default(),
            vec![
                Relaxed(1, 20),
                Strict(2, 20),
                Relaxed(3, 20),
                Strict(4, 600),
            ],
        ),
        (
            "large",
            Options::default(),
            vec![Strict(1, 80_000), Strict(2, 20), Strict(3, 5000)],
        ),
        (
            "frozen",
            maintained,
            vec![Strict(1, 20), Slice, Strict(2, 20), Strict(3, 20)],
        ),
    ];
    histories
        .into_iter()
        .filter(|(name, ..)| keep(name))
        .map(|(name, options, steps)| {
            let (earlier, image, rows) = write(PARTITION, 0, options, &steps);
            let (_, donor, _) = write(PARTITION + 1, 100, options, &steps);
            Base {
                name,
                image,
                earlier,
                donor,
                rows,
            }
        })
        .collect()
}

/// CRC-32 under the reflected IEEE polynomial, as frames, slots and the selector are summed.
fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0u32;
    for &byte in parts.iter().flat_map(|p| p.iter()) {
        c ^= u32::from(byte);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

const TAGS: [&[u8; 8]; 3] = [b"ExGroup2", b"ExEntry2", b"ExFloor2"];

/// Each frame's start and end in a log, its data length, and whether it lies in one unit.
fn frames(b: &[u8]) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for at in
        (UNIT..b.len().saturating_sub(64)).filter(|&i| TAGS.iter().any(|t| b[i..i + 8] == **t))
    {
        let n = u32::from_le_bytes(b[at + 56..at + 60].try_into().unwrap()) as usize;
        let (mut pos, mut first) = (at, true);
        for mut count in [64, n] {
            while count != 0 {
                if !first && pos.is_multiple_of(UNIT) {
                    pos += 8;
                }
                first = false;
                let size = count.min(UNIT - pos % UNIT);
                pos += size;
                count -= size;
            }
        }
        if pos <= b.len() {
            out.push((at, pos, n));
        }
    }
    out
}

fn active(image: &Image) -> String {
    let s = read_selector(&image["selector"]).unwrap();
    format!("{:032x}/", s.store)
}

/// A damaged image, the class it counts in and its reproduction.
struct Mutant {
    class: String,
    reproduction: String,
    image: Image,
}

fn files(image: &Image) -> Vec<String> {
    image
        .keys()
        .filter(|k| !k.ends_with('/'))
        .cloned()
        .collect()
}
fn file_role(name: &str) -> &'static str {
    let leaf = name.rsplit('/').next().unwrap();
    match leaf {
        "selector" => "selector",
        "0" => "slots",
        _ if leaf.starts_with('m') => "manifest",
        _ if leaf.starts_with('l') => "log",
        _ if leaf.starts_with('r') => "run",
        _ => "other",
    }
}

/// Every structural mutation of one base, with lengths below the first unit taken at
/// `stride`.
fn mutants(base: &Base, stride: usize, want: &dyn Fn(&str) -> bool, each: &mut dyn FnMut(Mutant)) {
    let mut push = |class: String, reproduction: String, image: Image| {
        if image != base.image {
            each(Mutant {
                class,
                reproduction: format!("{} {reproduction}", base.name),
                image,
            });
        }
    };
    let image = &base.image;
    let names = files(image);
    // Units from another valid image of the same role, or moved within the file.
    for name in &names {
        let b = &image[name];
        let role = file_role(name);
        let units = b.len().div_ceil(UNIT);
        let sources: [(&str, Option<&Vec<u8>>); 2] = [
            ("another partition", base.donor.get(name)),
            ("an earlier version", base.earlier.get(name)),
        ];
        for u in 0..units {
            let range = u * UNIT..((u + 1) * UNIT).min(b.len());
            for (source, other) in sources {
                let Some(other) = other else { continue };
                let Some(piece) = other.get(range.clone()) else {
                    continue;
                };
                let mut m = image.clone();
                m.get_mut(name).unwrap()[range.clone()].copy_from_slice(piece);
                push(
                    format!("{role} unit from {source}"),
                    format!("{name} unit {u} from {source}"),
                    m,
                );
            }
            // A group and its copy together, from another image.
            for (source, other) in sources {
                let range = u * UNIT..((u + 2) * UNIT).min(b.len());
                let Some(piece) = other.and_then(|o| o.get(range.clone())) else {
                    continue;
                };
                if u + 1 < units {
                    let mut m = image.clone();
                    m.get_mut(name).unwrap()[range].copy_from_slice(piece);
                    push(
                        format!("{role} two units from {source}"),
                        format!("{name} units {u} and {} from {source}", u + 1),
                        m,
                    );
                }
            }
            for v in (0..units + 1).filter(|&v| v != u) {
                let mut m = image.clone();
                let f = m.get_mut(name).unwrap();
                let piece = b[range.clone()].to_vec();
                if f.len() < v * UNIT + piece.len() {
                    f.resize(v * UNIT + piece.len(), 0);
                }
                f[v * UNIT..v * UNIT + piece.len()].copy_from_slice(&piece);
                let class = if v == units {
                    "appended past the end"
                } else {
                    "moved"
                };
                push(
                    format!("{role} unit {class}"),
                    format!("{name} unit {u} to {v}"),
                    m,
                );
            }
            if role == "slots" && u < 5 {
                // A root slot in a head's place and the converse, and another of its kind.
                let others = if u < 3 { [3, (u + 1) % 3] } else { [0, 7 - u] };
                for v in others {
                    let mut m = image.clone();
                    m.get_mut(name).unwrap()[v * UNIT..(v + 1) * UNIT]
                        .copy_from_slice(&b[range.clone()]);
                    push(
                        "slot of another kind or parity".into(),
                        format!("{name} slot {u} over {v}"),
                        m,
                    );
                }
                // A slot's header from another slot, its own checksum left in place.
                for v in (0..5).filter(|&v| v != u) {
                    let mut m = image.clone();
                    m.get_mut(name)
                        .unwrap()
                        .copy_within(v * UNIT..v * UNIT + 16, u * UNIT);
                    push(
                        "slot header from another slot".into(),
                        format!("{name} slot {u} header from slot {v}"),
                        m,
                    );
                }
            }
        }
        // A log's whole body after its first unit from another partition.
        if role == "log" {
            if let Some(body) = base.donor.get(name).and_then(|d| d.get(UNIT..)) {
                let mut m = image.clone();
                let f = m.get_mut(name).unwrap();
                f.truncate(UNIT);
                f.extend(body);
                push(
                    "log body from another partition".into(),
                    format!("{name} body from another partition"),
                    m,
                );
            }
        }
        // Headers from the same file in another image, and from another kind of file.
        for other in names.iter().filter(|o| file_role(o) != role) {
            let mut m = image.clone();
            let h = image[other][..16.min(image[other].len())].to_vec();
            if b.len() >= h.len() {
                m.get_mut(name).unwrap()[..h.len()].copy_from_slice(&h);
                push(
                    format!("{role} header from a {}", file_role(other)),
                    format!("{name} header from {other}"),
                    m,
                );
            }
        }
        // Cut to every length below its first unit.
        for len in (0..b.len().min(UNIT)).step_by(stride) {
            if !want(&format!("{} {name} cut to {len}", base.name)) {
                continue;
            }
            let mut m = image.clone();
            m.get_mut(name).unwrap().truncate(len);
            push(
                format!("{role} cut below its first unit"),
                format!("{name} cut to {len}"),
                m,
            );
        }
    }
    // Frames and groups: from another partition or an earlier version, trailing bytes
    // resealed inside a valid frame, and fields at zero, one and their maximum.
    for name in names.iter().filter(|n| file_role(n) == "log") {
        let b = &image[name];
        for (i, &(at, end, n)) in frames(b).iter().enumerate() {
            for (source, other) in [
                ("another partition", base.donor.get(name)),
                ("an earlier version", base.earlier.get(name)),
            ] {
                let Some(piece) = other.and_then(|o| o.get(at..end)) else {
                    continue;
                };
                let mut m = image.clone();
                m.get_mut(name).unwrap()[at..end].copy_from_slice(piece);
                push(
                    format!("frame from {source}"),
                    format!("{name} frame {i} from {source}"),
                    m,
                );
            }
            if at % UNIT + 64 + n > UNIT {
                continue;
            }
            let original = &b[at..end];
            let copies: Vec<usize> = (UNIT..b.len().saturating_sub(end - at))
                .filter(|&o| o != at && &b[o..o + (end - at)] == original)
                .collect();
            let reseal = |header: &mut Vec<u8>, data: &[u8]| {
                let sum = crc32(&[&header[..60], data]);
                header[60..64].copy_from_slice(&sum.to_le_bytes());
            };
            for (what, extra) in [
                ("one byte 0x55", vec![0x55]),
                ("ten zero bytes", vec![0; 10]),
                ("sixteen zero bytes", vec![0; 16]),
            ] {
                if at % UNIT + 64 + n + extra.len() > UNIT {
                    continue;
                }
                let mut header = b[at..at + 64].to_vec();
                header[56..60].copy_from_slice(&((n + extra.len()) as u32).to_le_bytes());
                let mut data = b[at + 64..at + 64 + n].to_vec();
                data.extend(&extra);
                reseal(&mut header, &data);
                for both in [false, true] {
                    let mut m = image.clone();
                    let f = m.get_mut(name).unwrap();
                    for o in std::iter::once(at).chain(copies.iter().copied().filter(|_| both)) {
                        if f.len() < o + 64 + data.len() {
                            f.resize(o + 64 + data.len(), 0);
                        }
                        f[o..o + 64].copy_from_slice(&header);
                        f[o + 64..o + 64 + data.len()].copy_from_slice(&data);
                    }
                    let copies = if both { " and its copy" } else { "" };
                    push(
                        format!("frame with {what} after its record{copies}"),
                        format!("{name} frame {i} {what}{copies}"),
                        m,
                    );
                }
            }
            // A further frame of the group after this one, carrying only zero bytes.
            for (what, zeros) in [("ten zero bytes", 10), ("sixteen zero bytes", 16)] {
                if end % UNIT + 64 + zeros > UNIT || end % UNIT == 0 {
                    continue;
                }
                let mut header = b"ExEntry2".to_vec();
                header.extend(&b[at + 8..at + 48]);
                let logical =
                    u64::from_le_bytes(b[at + 48..at + 56].try_into().unwrap()) + n as u64;
                header.extend(logical.to_le_bytes());
                header.extend((zeros as u32).to_le_bytes());
                header.extend([0; 4]);
                let data = vec![0; zeros];
                reseal(&mut header, &data);
                for both in [false, true] {
                    let mut m = image.clone();
                    let f = m.get_mut(name).unwrap();
                    let shift = end - at;
                    for o in std::iter::once(at).chain(copies.iter().copied().filter(|_| both)) {
                        let o = o + shift;
                        if f.len() < o + 64 + zeros {
                            f.resize(o + 64 + zeros, 0);
                        }
                        f[o..o + 64].copy_from_slice(&header);
                        f[o + 64..o + 64 + zeros].copy_from_slice(&data);
                    }
                    let copies = if both { " and its copy" } else { "" };
                    push(
                        format!("frame appended with {what}{copies}"),
                        format!("{name} frame {i} followed by {what}{copies}"),
                        m,
                    );
                }
            }
            for (field, offset, width) in [
                ("session", 32, 8),
                ("origin", 40, 8),
                ("logical offset", 48, 8),
                ("length", 56, 4),
            ] {
                for (v, value) in [("zero", 0u64), ("one", 1), ("maximum", u64::MAX)] {
                    let mut header = b[at..at + 64].to_vec();
                    header[offset..offset + width].copy_from_slice(&value.to_le_bytes()[..width]);
                    reseal(&mut header, &b[at + 64..at + 64 + n]);
                    let mut m = image.clone();
                    m.get_mut(name).unwrap()[at..at + 64].copy_from_slice(&header);
                    push(
                        format!("frame {field} at {v}, resealed"),
                        format!("{name} frame {i} {field} {v}"),
                        m,
                    );
                }
            }
        }
    }
    // Slot and selector fields at zero, one and their maximum, resealed.
    let slots = active(image) + "0";
    let fields: [(&str, &str, usize, usize, usize); 13] = [
        ("slot", "generation", 32, 8, UNIT),
        ("slot", "epoch", 40, 8, UNIT),
        ("slot", "manifest number", 48, 4, UNIT),
        ("slot", "flags", 52, 4, UNIT),
        ("slot", "manifest identity", 56, 8, UNIT),
        ("slot", "frozen log", 64, 4, UNIT),
        ("slot", "live log", 68, 4, UNIT),
        ("slot", "frozen identity", 72, 8, UNIT),
        ("slot", "live identity", 80, 8, UNIT),
        ("slot", "commit", 88, 8, UNIT),
        ("slot", "root generation or first table", 96, 8, UNIT),
        ("slot", "live end or table", 112, 8, UNIT),
        ("selector", "store", 32, 8, 64),
    ];
    for (kind, field, offset, width, size) in fields {
        let targets: Vec<(String, usize)> = if kind == "slot" {
            (0..5).map(|s| (slots.clone(), s * UNIT)).collect()
        } else {
            vec![("selector".into(), 0)]
        };
        for (name, start) in targets {
            for (v, value) in [("zero", 0u64), ("one", 1), ("maximum", u64::MAX)] {
                let mut m = image.clone();
                let f = &mut m.get_mut(&name).unwrap()[start..start + size];
                f[offset..offset + width].copy_from_slice(&value.to_le_bytes()[..width]);
                let sum = crc32(&[&f[..size - 4]]);
                f[size - 4..].copy_from_slice(&sum.to_le_bytes());
                let which = if kind == "slot" {
                    ["root", "root", "root", "head", "head"][start / UNIT]
                } else {
                    ""
                };
                push(
                    format!("{kind} {which} {field} at {v}"),
                    format!("{name} at {start} {field} {v}"),
                    m,
                );
            }
        }
    }
    // Names added, missing, or made a directory.
    let dir = active(image);
    // A numbered file whose header is cut inside its checksum, where format probing reads.
    for len in [8, 9, 11, 12] {
        let mut m = image.clone();
        m.insert(
            "0".into(),
            b"ExBS\r\n\x1a\0\x02\x00\x01\x00"[..len].to_vec(),
        );
        push(
            "short header at the partition".into(),
            format!("0 of {len} bytes added"),
            m,
        );
    }
    let staged = [
        "x",
        "0.stage",
        "m99.stage",
        "m18446744073709551615.stage",
        "t99",
        "l99",
        "l2-0000000000000063",
        "r99",
    ];
    for extra in ["selector-notes", "selector.stage", "x"]
        .iter()
        .map(|n| n.to_string())
        .chain(staged.iter().map(|n| format!("{dir}{n}")))
    {
        let mut m = image.clone();
        m.insert(extra.clone(), image["selector"].clone());
        push("name added".into(), format!("{extra} added"), m);
        let mut m = image.clone();
        m.insert(extra.clone() + "/", Vec::new());
        push("directory added".into(), format!("{extra}/ added"), m);
    }
    for name in &names {
        let mut m = image.clone();
        m.remove(name);
        push(
            format!("{} missing", file_role(name)),
            format!("{name} missing"),
            m.clone(),
        );
        m.insert(name.clone() + "/", Vec::new());
        push(
            format!("{} made a directory", file_role(name)),
            format!("{name} made a directory"),
            m,
        );
    }
}

/// Every law an image breaks.
type Reader<'a> = &'a dyn Fn(&Image) -> Result<(Rows, u64), String>;

fn judge(base: &Base, image: &Image, reader: Reader) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reader(image)))
        .unwrap_or_else(|_| Err("panicked".into()));
    let (written, after, probe) = writer_then(image, 100, Some(()));
    for (who, r) in [
        ("reader", read.as_ref().err()),
        ("writer", written.as_ref().err()),
    ] {
        if r.is_some_and(|e| e == "panicked") {
            out.push(("panic", format!("the {who} panicked")));
        }
    }
    if !out.is_empty() {
        return out;
    }
    match (&read, &written) {
        (Ok((r, end)), Ok(w)) => {
            if r != w {
                out.push((
                    "decoders-disagree",
                    format!("reader {} rows, writer {}", r.len(), w.len()),
                ));
            }
            if let Some((k, _)) = w.iter().find(|(k, v)| base.rows.get(k) != Some(v)) {
                out.push((
                    "foreign-row",
                    format!("row {k:?} was never acknowledged in this partition"),
                ));
            }
            // An open that returns rows returns a writer that commits.
            let probed = matches!(probe, Some(Ok(())));
            if !probed {
                out.push((
                    "opened-writer-refuses",
                    format!("the opened writer's first commit answered {probe:?}"),
                ));
            }
            // The writer's own writes keep the same rows and the same end.
            let own = |rows: Rows| {
                rows.into_iter()
                    .filter(|(k, _)| k[..] != [PROBE])
                    .collect::<Rows>()
            };
            match (reader(&after), writer(&after, 101).0) {
                (Ok((again, later)), Ok(second))
                    if own(again.clone()) == *w
                        && own(second.clone()) == *w
                        && later == end + u64::from(probed) => {}
                (a, s) => out.push((
                    "unstable",
                    format!(
                        "after the writer's open: reader {:?}, writer {:?}, first end {end}",
                        a.map(|(r, e)| (r.len(), e)),
                        s.map(|r| r.len())
                    ),
                )),
            }
        }
        (Ok((r, _)), Err(e)) => out.push((
            "decoders-disagree",
            format!("reader {} rows, writer refused: {e}", r.len()),
        )),
        (Err(e), Ok(w)) => out.push((
            "decoders-disagree",
            format!("writer {} rows, reader refused: {e}", w.len()),
        )),
        (Err(_), Err(_)) => {}
    }
    out
}

/// Format 1's opener and destroy, pointed at the partition and at each directory in it,
/// with where each was pointed. An empty partition is format 1's to create.
fn format1(image: &Image) -> Vec<(&'static str, String, String)> {
    let mut out = Vec::new();
    if image.is_empty() {
        return out;
    }
    let mut targets = vec![String::new()];
    targets.extend(
        image
            .keys()
            .filter(|k| {
                k.strip_suffix('/')
                    .is_some_and(|d| !d.contains('/') && incarnation_name(d))
            })
            .cloned(),
    );
    for target in targets {
        for destroy in [false, true] {
            let root = materialize(image);
            let path = root.path().join(&target);
            let before = Tree::take(root.path()).image();
            let legacy = crate::Directory::default();
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if destroy {
                    legacy.destroy(&path).map_err(|e| format!("{e:?}"))
                } else {
                    legacy
                        .open(&path, 1)
                        .map(drop)
                        .map_err(|e| format!("{e:?}"))
                }
            }))
            .unwrap_or_else(|_| Err("panicked".into()));
            let after = Tree::take(root.path()).image();
            let call = if destroy { "destroy" } else { "open" };
            let at = if target.is_empty() {
                "the partition"
            } else {
                "an incarnation directory"
            };
            let group = format!("format 1's {call} at {at}");
            if answer.as_ref().is_err_and(|e| e == "panicked") {
                out.push((
                    "panic",
                    group.clone(),
                    format!("format 1's {call} panicked at '{target}'"),
                ));
            }
            if after != before {
                let changed: BTreeSet<_> = after
                    .keys()
                    .chain(before.keys())
                    .filter(|k| after.get(*k) != before.get(*k))
                    .cloned()
                    .collect();
                out.push(("format1-changed", group, format!("format 1's {call} at '{target}' answered {answer:?} and changed {changed:?}")));
            }
        }
    }
    out
}

/// Every image a cut of a creation and of a destroy leaves, for format 1's check.
fn interrupted() -> Vec<(String, Image)> {
    let mut out = Vec::new();
    for destroy in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let host = NativeDirectory::new(PARTITION, Default::default());
        if destroy {
            let mut h = host.create(root.path(), 11, 1).unwrap();
            h.commit(&put(&[1], 20), Durability::Strict).unwrap();
            host.close(h).unwrap();
        }
        let mut m = Tree::take(root.path()).model();
        host.events.take();
        if destroy {
            host.destroy(root.path()).unwrap();
        } else {
            drop(host.create(root.path(), 11, 1).unwrap());
        }
        let mut seen = BTreeSet::new();
        let call = if destroy { "destroy" } else { "creation" };
        for (i, op) in host
            .events
            .take()
            .iter()
            .filter(|op| op.changes())
            .map(Some)
            .chain([None])
            .enumerate()
        {
            m.images(root.path(), |image| {
                if seen.insert(digest(&image)) {
                    out.push((format!("{call} cut before operation {i}"), image));
                }
            });
            if let Some(op) = op {
                m.step(op);
            }
        }
    }
    out
}

fn explore(stride: usize, only: Option<&[&str]>) -> (Vec<Violation>, usize) {
    let mut found = Vec::new();
    let mut count = 0;
    let wanted = |r: &str| only.is_none_or(|o| o.contains(&r));
    let wanted = &wanted;
    // Each base is explored on its own thread.
    let results: Vec<(Vec<Violation>, usize)> = std::thread::scope(|scope| {
        // A subset builds only the bases its reproductions name.
        let named =
            |name: &str| only.is_none_or(|o| o.iter().any(|r| r.starts_with(&format!("{name} "))));
        let threads: Vec<_> = bases(&named)
            .into_iter()
            .map(|base| {
                scope.spawn(move || {
                    let (mut found, mut count) = (Vec::new(), 0);
                    let whole = only.is_none();
                    let empty = Image::new();
                    let written = format1(if whole { &base.image } else { &empty })
                        .into_iter()
                        .map(|(law, group, detail)| (law, format!("valid store, {group}"), detail));
                    let judged = (if whole {
                        judge(&base, &base.image, &super::reader)
                    } else {
                        Vec::new()
                    })
                    .into_iter()
                    .map(|(law, detail)| (law, "valid store".into(), detail));
                    for (law, group, detail) in judged.chain(written) {
                        found.push(Violation {
                            instrument: "images",
                            law,
                            group,
                            reproduction: format!("{} as written", base.name),
                            detail,
                        });
                    }
                    mutants(&base, stride, wanted, &mut |m| {
                        if !wanted(&m.reproduction) {
                            return;
                        }
                        count += 1;
                        let mut broken: Vec<(&str, String, String)> =
                            judge(&base, &m.image, &super::reader)
                                .into_iter()
                                .map(|(law, detail)| (law, m.class.clone(), detail))
                                .collect();
                        // Damage confined to the head slots leaves the store whole, except where
                        // it leaves two valid heads of one generation or the newer valid head above
                        // every root: both decoders refuse those (§6).
                        let slots = active(&base.image) + "0";
                        let heads_only = m.image.len() == base.image.len()
                            && m.image
                                .iter()
                                .all(|(k, v)| *k == slots || base.image.get(k) == Some(v))
                            && m.image.get(&slots).is_some_and(|v| {
                                v.len() == 5 * UNIT
                                    && v[..3 * UNIT] == base.image[&slots][..3 * UNIT]
                            });
                        let refused = heads_only && {
                            let v = &m.image[&slots];
                            let store = read_selector(&m.image["selector"]).unwrap().store;
                            let unit = |s: usize| &v[s * UNIT..(s + 1) * UNIT];
                            let heads: Vec<_> =
                                (3..5).filter_map(|s| read_head(unit(s), store)).collect();
                            let newest = (0..3)
                                .filter_map(|s| read_root(unit(s)))
                                .map(|r| r.generation)
                                .max();
                            let head = heads.iter().max_by_key(|h| h.generation);
                            (heads.len() == 2 && heads[0].generation == heads[1].generation)
                                || head.is_some_and(|h| Some(h.root) > newest)
                        };
                        let read = super::reader(&m.image).map(|r| r.0);
                        if heads_only
                            && if refused {
                                read.is_ok()
                            } else {
                                read != Ok(base.rows.clone().into_iter().collect())
                            }
                        {
                            broken.push((
                                "head-damage-refused",
                                m.class.clone(),
                                format!("{:?}", super::reader(&m.image).err()),
                            ));
                        }
                        // Bytes past the end the cut model allows a unit to hold: the store opens whole.
                        if m.class == "log unit appended past the end"
                            && super::reader(&m.image).map(|r| r.0)
                                != Ok(base.rows.clone().into_iter().collect())
                        {
                            broken.push((
                                "appended-unit-refused",
                                m.class.clone(),
                                format!("{:?}", super::reader(&m.image).err()),
                            ));
                        }
                        // Format 1 is pointed at names and short headers a format 2 directory can hold.
                        let short = m.class.ends_with("cut below its first unit")
                            && m.reproduction
                                .rsplit(' ')
                                .next()
                                .and_then(|n| n.parse::<usize>().ok())
                                .is_some_and(|n| n <= 16);
                        if short
                            || m.class.contains("short header")
                            || m.class.contains("added")
                            || m.class.contains("missing")
                            || m.class.contains("directory")
                        {
                            broken.extend(format1(&m.image).into_iter().map(
                                |(law, group, detail)| {
                                    (law, format!("{}, {group}", m.class), detail)
                                },
                            ));
                        }
                        for (law, group, detail) in broken {
                            found.push(Violation {
                                instrument: "images",
                                law,
                                group,
                                reproduction: m.reproduction.clone(),
                                detail,
                            });
                        }
                    });
                    (found, count)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    for (f, c) in results {
        found.extend(f);
        count += c;
    }
    if wanted("format 1 selector-notes added") {
        found.extend(format1_store());
    }
    let interrupted = if only.is_none_or(|o| o.iter().any(|r| r.contains(" cut before "))) {
        interrupted()
    } else {
        Vec::new()
    };
    for (reproduction, image) in interrupted {
        if !wanted(&reproduction) {
            continue;
        }
        count += 1;
        for (law, at, detail) in format1(&image) {
            let group =
                reproduction.split(" cut").next().unwrap().to_owned() + " interrupted, " + &at;
            found.push(Violation {
                instrument: "images",
                law,
                group,
                reproduction: reproduction.clone(),
                detail,
            });
        }
    }
    (grouped(found), count)
}

fn report(found: &[Violation], failures: &[String]) -> String {
    let mut s = String::new();
    for v in found {
        s += &format!(
            "{} | {} | {} | {} | {}\n",
            v.instrument, v.law, v.group, v.reproduction, v.detail
        );
    }
    s + &failures.join("\n")
}

#[test]
#[ignore = "hourly: every structural mutation of every base, every length below a first unit"]
fn hourly_damaged_images_agree_between_writer_and_reader() {
    let t = std::time::Instant::now();
    let (found, count) = explore(1, None);
    let failures = compare("images", &found, &|_| true);
    println!(
        "image mutator: {count} images, {} findings in {:?}",
        found.len(),
        t.elapsed()
    );
    assert!(failures.is_empty(), "{}", report(&found, &failures));
}

/// The gate's subset: each pinned reproduction still breaks its law.
#[test]
fn damaged_images_find_exactly_the_pinned_findings() {
    let pins = pinned("images");
    let only: Vec<&str> = pins.iter().map(|p| p.reproduction.as_str()).collect();
    let (found, _) = explore(1, Some(&only));
    let failures = compare("images", &found, &|_| true);
    assert!(failures.is_empty(), "{}", report(&found, &failures));
}

/// The decoders' comparison refuses a seeded reader that accepts what the writer refuses.
#[test]
fn the_image_mutator_refuses_an_accepting_reader() {
    let base = bases(&|name| name == "groups").remove(0);
    let mut cut = base.image.clone();
    let slots = active(&cut) + "0";
    cut.get_mut(&slots).unwrap().truncate(0);
    let rows: Rows = base.rows.clone().into_iter().collect();
    let accepting = move |_: &Image| Ok((rows.clone(), 4));
    let seeded = judge(&base, &cut, &accepting);
    let refused = seeded
        .iter()
        .find(|v| v.0 == "decoders-disagree")
        .expect("the seeded reader is refused");
    assert!(judge(&base, &cut, &super::reader).is_empty());
    println!("seed: {}: {}", refused.0, refused.1);
}

/// A format 1 store beside an unrelated name that begins as format 2's selector does.
fn format1_store() -> Vec<Violation> {
    let root = tempfile::tempdir().unwrap();
    let legacy = crate::Directory::default();
    let mut h = legacy.open(root.path(), 1).unwrap();
    h.commit(&put(&[1], 20), Durability::Strict).unwrap();
    legacy.close(h).unwrap();
    fs::write(root.path().join("selector-notes"), b"notes").unwrap();
    match legacy.open(root.path(), 1) {
        Ok(h) if h.get(&[1]).unwrap() == Some(value(&[1], 20)) => Vec::new(),
        other => vec![Violation {
            instrument: "images",
            law: "format1-refused",
            group: "format 1 store with a name added".into(),
            reproduction: "format 1 selector-notes added".into(),
            detail: format!("format 1's open answered {:?}", other.map(drop)),
        }],
    }
}
