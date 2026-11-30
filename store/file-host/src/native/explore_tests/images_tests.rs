//! The image mutator: valid stores the host wrote, damaged by structure (a unit, frame,
//! slot or header from another valid image or moved, trailing bytes inside a resealed
//! frame, a field at zero, one or its maximum, a file cut short, a name added, missing
//! or made a directory), each opened by the writer and the independent reader.
use super::*;
use exact_store_web::native::{read_head, read_root, read_selector, HEADS, SLOTS};

/// A valid store, an earlier image of it, the same history in another partition, the same
/// history's keys and lengths with other values in a third (a twin whose run files have the
/// same shape), every row its partition acknowledged, and the parts and table roots its
/// layout names, by file name, offset and length.
struct Base {
    name: &'static str,
    image: Image,
    earlier: Image,
    donor: Image,
    twin: Image,
    rows: BTreeMap<Vec<u8>, Vec<u8>>,
    parts: Vec<(String, usize, usize)>,
    pages: Vec<(String, usize, usize)>,
}

#[derive(Clone, Copy)]
enum Commit {
    Strict(u8, usize),
    Relaxed(u8, usize),
    /// One maintenance slice.
    Slice,
    /// Maintenance until none is owed.
    Drain,
}
use Commit::*;

/// Writes a history to `partition`, with keys offset by `shift` and values' bytes by
/// `flip`; returns the tree after its first commit, the final tree and the rows.
fn write(
    partition: u128,
    (shift, flip): (u8, u8),
    options: Options,
    steps: &[Commit],
) -> (Image, Image, BTreeMap<Vec<u8>, Vec<u8>>) {
    let root = tempfile::tempdir().unwrap();
    let host = NativeDirectory::new(partition, options).with_seal(32 << 10);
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
            Drain => {
                while h.maintain().unwrap() {}
                continue;
            }
        };
        let key = [key + shift];
        let row = vec![key[0] ^ flip; size];
        let batch = Batch::new([Operation::Put(key.to_vec(), row.clone())]).unwrap();
        h.commit(&batch, mode).unwrap();
        rows.insert(key.to_vec(), row);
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
    let layered = Options {
        freeze_bytes: 1,
        level_bytes: 200,
        level_ratio: std::num::NonZeroU64::new(2).unwrap(),
        ..Default::default()
    };
    let histories: [(&str, Options, Vec<Commit>); 6] = [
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
        // Flushes, a join and a merge write parts of two blocks and more into run files.
        (
            "parts",
            layered,
            vec![
                Strict(1, 1000),
                Drain,
                Strict(2, 1000),
                Drain,
                Strict(3, 1000),
                Drain,
                Strict(4, 1000),
                Drain,
                Strict(5, 20),
                Drain,
            ],
        ),
        // Flushes write values of 1 KiB and more apart into a value file, one at the
        // threshold, and merges move their pointers.
        (
            "values",
            layered,
            vec![
                Strict(1, 5000),
                Drain,
                Strict(2, 20),
                Drain,
                Strict(3, 1024),
                Drain,
                Strict(4, 6000),
                Drain,
            ],
        ),
        // Of two values in a value file, one is overwritten apart and the other inline, so
        // cleaning relocates the new value, rewrites the part that names it and retires
        // the file.
        (
            "relocated",
            layered,
            vec![
                Strict(1, 6000),
                Strict(2, 6000),
                Drain,
                Strict(1, 4100),
                Strict(2, 20),
                Drain,
            ],
        ),
    ];
    histories
        .into_iter()
        .filter(|(name, ..)| keep(name))
        .map(|(name, options, steps)| {
            let (earlier, image, rows) = write(PARTITION, (0, 0), options, &steps);
            let (_, donor, _) = write(PARTITION + 1, (100, 0), options, &steps);
            let (_, twin, _) = write(PARTITION + 2, (0, 0x5a), options, &steps);
            let (parts, pages) = layout_of(&image);
            Base {
                name,
                image,
                earlier,
                donor,
                twin,
                rows,
                parts,
                pages,
            }
        })
        .collect()
}

/// The parts and table roots an image's layout names, by file name, offset and length,
/// read by the writer.
fn layout_of(image: &Image) -> (Vec<(String, usize, usize)>, Vec<(String, usize, usize)>) {
    let root = materialize(image);
    let host = NativeDirectory::new(PARTITION, Default::default());
    let dir = active(image);
    let mut h = host.open(root.path(), 1).unwrap();
    let name = |file: u32| format!("{dir}r{file}");
    let parts = h.layout_tables().unwrap().into_iter().flatten();
    let parts = parts.map(|p| (name(p.file), p.offset as usize, p.length as usize));
    let slots = &image[&(dir.clone() + "0")];
    let store = read_selector(&image["selector"]).unwrap().store;
    let layout = exact_store_web::native::read_slots(slots, store)
        .unwrap()
        .layout;
    let pages = layout
        .tables
        .iter()
        .map(|r| (name(r.file), r.offset as usize, 4096));
    (parts.collect(), pages.collect())
}

/// CRC-32C, as format 1 closes a block.
fn crc32c(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &byte in bytes {
        c ^= u32::from(byte);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0x82F6_3B78
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A part's data blocks, by offset and length within it: from its 16-byte header to where
/// its index begins, each closed by the CRC-32C of what precedes it.
fn blocks(part: &[u8]) -> Vec<(usize, usize)> {
    let footer = part.len() - 40;
    let index = footer - u32::from_le_bytes(part[footer..footer + 4].try_into().unwrap()) as usize;
    let (mut out, mut start) = (Vec::new(), 16);
    let mut end = start + 8;
    while end + 4 <= index {
        let closed = u32::from_le_bytes(part[end..end + 4].try_into().unwrap());
        if crc32c(&part[start..end]) == closed {
            out.push((start, end + 4 - start));
            start = end + 4;
            end = start + 8;
        } else {
            end += 1;
        }
    }
    out
}

/// Run files, parts, data blocks and table pages of another store and of another file of
/// this store: a whole run file, its header, each part whole and its blocks together, each
/// block alone and each table root (LLP 1172.026.004.002.001 §5, O5).
fn run_mutants(base: &Base, push: &mut dyn FnMut(String, String, Image)) {
    let image = &base.image;
    // A staged spare is empty until its first use writes its header: it has none to take.
    let runs: Vec<&String> = files(image)
        .iter()
        .filter(|n| file_role(n) == "run" && image[*n].len() >= 64)
        .map(|n| image.get_key_value(n).unwrap().0)
        .collect();
    // The same file in another store's image, by its name within the incarnation.
    let leaf = |name: &str| name.rsplit('/').next().unwrap().to_owned();
    let same = |other: &'_ Image, name: &str| other.get(&(active(other) + &leaf(name))).cloned();
    for &name in &runs {
        for (source, other) in [
            ("another store", same(&base.donor, name)),
            ("another store of the same shape", same(&base.twin, name)),
        ] {
            let Some(other) = other else { continue };
            let mut m = image.clone();
            m.insert(name.clone(), other.clone());
            push(
                format!("run file from {source}"),
                format!("{name} from {source}"),
                m.clone(),
            );
            let mut m = image.clone();
            let len = 64.min(other.len()).min(image[name].len());
            m.get_mut(name).unwrap()[..len].copy_from_slice(&other[..len]);
            push(
                format!("run file header from {source}"),
                format!("{name} header from {source}"),
                m,
            );
        }
        // A header naming another store or another file, under a sum that holds.
        for (field, at, width) in [("store", 36, 16), ("file", 52, 8)] {
            let mut m = image.clone();
            let f = m.get_mut(name).unwrap();
            f[at..at + width].iter_mut().for_each(|b| *b ^= 0x5a);
            let sum = crc32(&[&f[..60]]);
            f[60..64].copy_from_slice(&sum.to_le_bytes());
            push(
                format!("run file header naming another {field}, resealed"),
                format!("{name} header {field} resealed"),
                m,
            );
        }
        for &other in runs.iter().filter(|o| **o != name) {
            let mut m = image.clone();
            m.insert(name.clone(), image[other].clone());
            push(
                "run file from another file of this store".into(),
                format!("{name} replaced by {other}"),
                m.clone(),
            );
            let mut m = image.clone();
            m.get_mut(name).unwrap()[..64].copy_from_slice(&image[other][..64]);
            push(
                "run file header from another file of this store".into(),
                format!("{name} header from {other}"),
                m,
            );
        }
    }
    let twin = |name: &str, at: usize, len: usize| {
        Some(same(&base.twin, name)?.get(at..at + len)?.to_vec())
    };
    for (i, (name, at, len)) in base.parts.iter().enumerate() {
        let (at, len) = (*at, *len);
        if let Some(piece) = twin(name, at, len) {
            let mut m = image.clone();
            m.get_mut(name).unwrap()[at..at + len].copy_from_slice(&piece);
            push(
                "part from another store of the same shape".into(),
                format!("{name} part {i} from the twin"),
                m,
            );
        }
        let found = blocks(&image[name][at..at + len]);
        if let (Some(first), Some(last)) = (found.first(), found.last()) {
            let span = at + first.0..at + last.0 + last.1;
            if let Some(piece) = twin(name, span.start, span.len()) {
                let mut m = image.clone();
                m.get_mut(name).unwrap()[span].copy_from_slice(&piece);
                push(
                    "data blocks of a part from another store of the same shape".into(),
                    format!("{name} part {i} blocks from the twin"),
                    m,
                );
            }
        }
        for (j, &(start, size)) in found.iter().enumerate() {
            let Some(piece) = twin(name, at + start, size) else {
                continue;
            };
            let mut m = image.clone();
            m.get_mut(name).unwrap()[at + start..at + start + size].copy_from_slice(&piece);
            push(
                "data block from another store of the same shape".into(),
                format!("{name} part {i} block {j} from the twin"),
                m,
            );
        }
        // Another part of this store, of the same length, in its place.
        for (k, (other, from, size)) in base.parts.iter().enumerate() {
            if k == i || *size != len || (other == name && *from == at) {
                continue;
            }
            let mut m = image.clone();
            let piece = image[other][*from..*from + len].to_vec();
            m.get_mut(name).unwrap()[at..at + len].copy_from_slice(&piece);
            push(
                "part from another file of this store".into(),
                format!("{name} part {i} replaced by part {k}"),
                m,
            );
        }
    }
    for (i, (name, at, len)) in base.pages.iter().enumerate() {
        if let Some(piece) = twin(name, *at, *len) {
            let mut m = image.clone();
            m.get_mut(name).unwrap()[*at..*at + *len].copy_from_slice(&piece);
            push(
                "table page from another store of the same shape".into(),
                format!("{name} table {i} from the twin"),
                m,
            );
        }
    }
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

/// The same file in another partition's image: by its name within the incarnation, or by
/// its own name outside one.
fn same_file<'a>(other: &'a Image, name: &str) -> Option<&'a Vec<u8>> {
    match name.rsplit_once('/') {
        Some((_, leaf)) => other.get(&(active(other) + leaf)),
        None => other.get(name),
    }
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
    run_mutants(base, &mut push);
    values_tests::value_mutants(base, &mut push);
    // Units from another valid image of the same role, or moved within the file.
    for name in &names {
        let b = &image[name];
        let role = file_role(name);
        let units = b.len().div_ceil(UNIT);
        let sources: [(&str, Option<&Vec<u8>>); 2] = [
            ("another partition", same_file(&base.donor, name)),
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
            if let Some(body) = same_file(&base.donor, name).and_then(|d| d.get(UNIT..)) {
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
            // The file cut at each boundary of the frame (§6, Lengths).
            for (edge, len) in [("start", at), ("end", end)] {
                let mut m = image.clone();
                m.get_mut(name).unwrap().truncate(len);
                push(
                    "log cut at a frame boundary".into(),
                    format!("{name} cut at frame {i} {edge}"),
                    m,
                );
            }
            for (source, other) in [
                ("another partition", same_file(&base.donor, name)),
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
                ("a second record", b[at + 64..at + 64 + n].to_vec()),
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
    let fields = [
        ("generation", 32, 8, 0..SLOTS),
        ("epoch", 40, 8, 0..SLOTS),
        ("next file number", 48, 4, 0..SLOTS),
        ("flags", 52, 4, 0..SLOTS),
        ("frozen log", 56, 4, 0..SLOTS),
        ("frozen file", 60, 4, 0..SLOTS),
        ("frozen identity", 64, 8, 0..SLOTS),
        ("frozen frame", 72, 8, 0..SLOTS),
        ("live log", 96, 4, 0..SLOTS),
        ("live file", 100, 4, 0..SLOTS),
        ("live identity", 104, 8, 0..SLOTS),
        ("live frame", 112, 8, 0..SLOTS),
        ("frozen end", 136, 8, 0..SLOTS),
        ("commit", 144, 8, 0..SLOTS),
        ("first table root", 152, 8, 0..HEADS),
        ("root generation", 152, 8, HEADS..SLOTS),
        ("frozen synced end", 160, 8, HEADS..SLOTS),
        ("live synced end", 168, 8, HEADS..SLOTS),
        ("durable generation", 176, 8, HEADS..SLOTS),
        ("first table root", 184, 8, HEADS..SLOTS),
    ];
    for (v, value) in [("zero", 0u64), ("one", 1), ("maximum", u64::MAX)] {
        let mut edit = |class: String, name: &str, start, size, field, offset, width| {
            let mut m = image.clone();
            let f = &mut m.get_mut(name).unwrap()[start..start + size];
            f[offset..offset + width].copy_from_slice(&value.to_le_bytes()[..width]);
            let sum = crc32(&[&f[..size - 4]]);
            f[size - 4..].copy_from_slice(&sum.to_le_bytes());
            push(class, format!("{name} at {start} {field} {v}"), m);
        };
        for (field, offset, width, targets) in &fields {
            for s in targets.clone() {
                let which = if s < HEADS { "root" } else { "head" };
                edit(
                    format!("slot {which} {field} at {v}"),
                    &slots,
                    s * UNIT,
                    UNIT,
                    *field,
                    *offset,
                    *width,
                );
            }
        }
        edit(
            format!("selector store at {v}"),
            "selector",
            0,
            64,
            "store",
            32,
            8,
        );
    }
    // Each pair of heads given one generation, resealed (§6, Counters).
    for (from, to) in (HEADS..SLOTS).flat_map(|from| {
        (HEADS..SLOTS)
            .filter(move |&to| to != from)
            .map(move |to| (from, to))
    }) {
        let mut m = image.clone();
        let f = m.get_mut(&slots).unwrap();
        let generation: [u8; 8] = f[from * UNIT + 32..from * UNIT + 40].try_into().unwrap();
        let unit = &mut f[to * UNIT..(to + 1) * UNIT];
        unit[32..40].copy_from_slice(&generation);
        let sum = crc32(&[&unit[..UNIT - 4]]);
        unit[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
        push(
            "heads of one generation".into(),
            format!("{slots} head {to} given head {from}'s generation"),
            m,
        );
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
        (Ok((r, end)), Ok((w, written_end))) => {
            if r != w || end != written_end {
                out.push((
                    "decoders-disagree",
                    format!(
                        "reader {} rows at {end}, writer {} at {written_end}",
                        r.len(),
                        w.len()
                    ),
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
            match (reader(&after), writer_then(&after, 101, None).0) {
                (Ok((again, later)), Ok((second, second_end)))
                    if own(again.clone()) == *w
                        && own(second.clone()) == *w
                        && later == second_end
                        && later == end + u64::from(probed) => {}
                (a, s) => out.push((
                    "unstable",
                    format!(
                        "after the writer's open: reader {:?}, writer {:?}, first end {end}",
                        a.map(|(r, e)| (r.len(), e)),
                        s.map(|(r, e)| (r.len(), e))
                    ),
                )),
            }
        }
        (Ok((r, _)), Err(e)) => out.push((
            "decoders-disagree",
            format!("reader {} rows, writer refused: {e}", r.len()),
        )),
        (Err(e), Ok((w, _))) => out.push((
            "decoders-disagree",
            format!("writer {} rows, reader refused: {e}", w.len()),
        )),
        (Err(_), Err(_)) => {}
    }
    out
}

/// Format 1's opener and destroy, pointed at the partition and at each directory in it,
/// with where each was pointed. An empty partition is format 1's to create. An image of a
/// partition's parent (`parent`) is pointed at each of its directories alone.
fn format1(image: &Image, parent: bool) -> Vec<(&'static str, String, String)> {
    format1_by(image, parent, true)
}
/// As `format1`; `names` false seeds format 2's guard to read headers alone.
fn format1_by(image: &Image, parent: bool, names: bool) -> Vec<(&'static str, String, String)> {
    let mut out = Vec::new();
    if image.is_empty() {
        return out;
    }
    let mut targets = match parent {
        true => Vec::new(),
        false => vec![String::new()],
    };
    // Of a partition's image, its incarnation directories; of its parent's, every
    // directory but an empty partition directory, which is format 1's to create in.
    let holds = |d: &str| (image.keys()).any(|k| k.len() > d.len() + 1 && k.starts_with(d));
    let format2 = |d: &str| incarnation_name(d.strip_suffix(".stage").unwrap_or(d));
    targets.extend(
        (image.keys())
            .filter_map(|k| k.strip_suffix('/'))
            .filter(|d| match parent {
                true => *d != "p" || holds(d),
                false => !d.contains('/') && format2(d),
            })
            .map(str::to_owned),
    );
    for target in targets {
        for destroy in [false, true] {
            let root = materialize(image);
            let path = root.path().join(&target);
            let before = Tree::take(root.path()).image();
            let legacy = crate::Directory {
                unguarded_names: !names,
                ..Default::default()
            };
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
            let leaf = target.rsplit('/').next().unwrap();
            let at = match leaf {
                "" | "p" => "the partition",
                "p.stage" => "the staged partition",
                _ if incarnation_name(leaf) => "an incarnation directory",
                _ if leaf.ends_with(".stage") => "a staged incarnation directory",
                _ => "a directory",
            };
            let group = format!("format 1's {call} at {at}");
            if answer.as_ref().is_err_and(|e| e == "panicked") {
                out.push((
                    "panic",
                    group.clone(),
                    format!("format 1's {call} panicked at '{target}'"),
                ));
            }
            let unmarked_partition =
                parent && leaf == "p" && !store_kind_creation::has_native_evidence(image, "p/");
            if after != before && !unmarked_partition {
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

/// Every image a cut of a creation, with the partition directory `p` absent and present,
/// and of a destroy leaves of `p`'s parent, for format 1's check.
fn interrupted(runs: std::ops::Range<usize>, defect: Defect) -> Vec<(String, Image)> {
    let mut out = Vec::new();
    for run in runs {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("p");
        let host = NativeDirectory::new(PARTITION, Default::default());
        host.medium.borrow_mut().defect = defect;
        let destroy = run == 2;
        if run > 0 {
            fs::create_dir(&p).unwrap();
        }
        if destroy {
            let mut h = host.create(&p, 11, 1).unwrap();
            h.commit(&put(&[1], 20), Durability::Strict).unwrap();
            host.close(h).unwrap();
        }
        let mut m = Tree::take(root.path()).model();
        host.events.take();
        if destroy {
            host.destroy(&p).unwrap();
        } else {
            drop(host.create(&p, 11, 1).unwrap());
        }
        let mut seen = BTreeSet::new();
        let call = ["creation", "creation in a present directory", "destroy"][run];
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
                    let written = format1(if whole { &base.image } else { &empty }, false)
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
                        // Damage confined to the head slots leaves the store whole if it leaves
                        // a consistent view. Both decoders refuse duplicate generations, heads
                        // above every root, a missing durable link or an unequal class.
                        let slots = active(&base.image) + "0";
                        let heads_only = m.image.len() == base.image.len()
                            && m.image
                                .iter()
                                .all(|(k, v)| *k == slots || base.image.get(k) == Some(v))
                            && m.image.get(&slots).is_some_and(|v| {
                                v.len() == SLOTS * UNIT
                                    && v[..HEADS * UNIT] == base.image[&slots][..HEADS * UNIT]
                            });
                        let refused = heads_only && {
                            let v = &m.image[&slots];
                            let store = read_selector(&m.image["selector"]).unwrap().store;
                            let unit = |s: usize| &v[s * UNIT..(s + 1) * UNIT];
                            let mut heads: Vec<_> = (HEADS..SLOTS)
                                .filter_map(|s| read_head(unit(s), store))
                                .collect();
                            heads.sort_by_key(|h| h.generation);
                            let newest = (0..HEADS)
                                .filter_map(|s| read_root(unit(s)))
                                .map(|r| r.generation)
                                .max();
                            heads.windows(2).any(|h| h[0].generation == h[1].generation)
                                || heads.last().is_some_and(|h| {
                                    let prior = heads.iter().any(|p| p.generation == h.durable);
                                    let unequal = h.synced
                                        && prior
                                        && heads.iter().any(|p| {
                                            p.synced
                                                && p.durable == h.durable
                                                && (p.root, p.ends) != (h.root, h.ends)
                                        });
                                    Some(h.root) > newest
                                        || unequal
                                        || (!h.synced && h.durable != 0 && !prior)
                                })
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
                            broken.extend(format1(&m.image, false).into_iter().map(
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
        interrupted(0..3, Defect::None)
    } else {
        Vec::new()
    };
    for (reproduction, image) in interrupted {
        if !wanted(&reproduction) {
            continue;
        }
        count += 1;
        for (law, at, detail) in format1(&image, true) {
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

#[test]
fn both_decoders_check_a_heads_shared_end_and_durable_generation() {
    use exact_store_web::native::{selector_bytes, slot_bytes, Selector, Slot};
    let store = 9;
    let selector = selector_bytes(Selector {
        partition: PARTITION,
        store,
    });
    let root = Slot {
        store,
        generation: 1,
        next: 4,
        logs: [2, 3],
        files: [2, 2],
        ids: [9, 9],
        frames: [UNIT as u64, 3 * UNIT as u64],
        firsts: [1, 2],
        ..Slot::default()
    };
    let head = slot_bytes(
        Slot {
            generation: 2,
            root: root.generation,
            ends: [5 * UNIT as u64; 2],
            ..root
        },
        true,
    );
    let mut slots = vec![0; SLOTS * UNIT];
    slots[..UNIT].copy_from_slice(&slot_bytes(root, false));
    slots[HEADS * UNIT..(HEADS + 1) * UNIT].copy_from_slice(&head);
    assert!(read_head(&head, store).is_some());
    assert!(exact_store_reader::native_head(&selector, &slots).is_some());
    for (field, at) in [("shared end", 161), ("durable generation", 180)] {
        let b = &mut slots[HEADS * UNIT..(HEADS + 1) * UNIT];
        b.copy_from_slice(&head);
        b[at] ^= 0x10;
        let sum = crc32(&[&b[..UNIT - 4]]);
        b[UNIT - 4..].copy_from_slice(&sum.to_le_bytes());
        assert!(
            read_head(b, store).is_none(),
            "writer accepted malformed {field}"
        );
        assert!(
            exact_store_reader::native_head(&selector, &slots).is_none(),
            "reader accepted malformed {field}"
        );
    }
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

/// Format 1 protects a partition once an image of native creation identifies it.
/// Its reserved names also protect a staged incarnation before its slots file is there.
fn format1_over_creation(names: bool) -> Vec<String> {
    let mut found = Vec::new();
    // What format 1 reads: the names, and the header of each unit of five in a file `0`.
    let mut seen = BTreeSet::new();
    let (mut images, mut opened) = (0, 0);
    for (reproduction, image) in interrupted(0..1, Defect::None) {
        images += 1;
        let read = |k: &String, b: &Vec<u8>| match k.ends_with("/0") {
            true => (
                k.clone(),
                (0..5)
                    .flat_map(|u| b.iter().skip(u * UNIT).take(16))
                    .copied()
                    .collect(),
            ),
            false => (k.clone(), Vec::new()),
        };
        if !seen.insert(digest(&image.iter().map(|(k, b)| read(k, b)).collect())) {
            continue;
        }
        opened += 1;
        for (law, at, detail) in format1_by(&image, true, names) {
            found.push(format!("{law} | {at} | {reproduction}: {detail}"));
        }
    }
    println!("format 1 pointed at every directory of {opened} of {images} creation images");
    found
}
#[test]
fn format_1_preserves_identified_creation_and_reserved_names() {
    assert_eq!(format1_over_creation(true), Vec::<String>::new());
    let seeded = format1_over_creation(false);
    let at = "format1-changed | format 1's open at a staged incarnation directory";
    let changed = seeded.iter().find(|f| f.starts_with(at));
    println!(
        "seed: {}",
        changed.expect("the guard by headers alone is refused")
    );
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

mod runs_tests;
mod values_tests;

#[path = "../../../../conformance/tests/file_host/store_kind/creation_native.rs"]
mod store_kind_creation;
