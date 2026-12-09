use super::*;
use exact_core_engine::TerminalNodeMeta;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&out[4..]).to_be_bytes());
    out
}

/// A PNG whose IHDR declares `width × height` 8-bit RGBA and whose data is empty.
fn forged_png(width: u32, height: u32) -> Vec<u8> {
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&chunk(b"IDAT", &[]));
    png.extend_from_slice(&chunk(b"IEND", &[]));
    png
}

fn tiny_rgba_png(pixel: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixel).unwrap();
    }
    out
}

/// Headers and whether each must be admitted to the decoder.
fn header_cases() -> Vec<(&'static str, Vec<u8>, bool)> {
    let side = 1u32 << 13; // 8192 × 8192 = MAX_SOURCE_PIXELS
    vec![
        ("1×1", forged_png(1, 1), true),
        ("at the cap", forged_png(side, side), true),
        ("one row over the cap", forged_png(side, side + 1), false),
        ("u32::MAX square", forged_png(u32::MAX, u32::MAX), false),
        ("wide and short", forged_png(u32::MAX, 1), false),
        ("zero width", forged_png(0, 1), false),
        ("no signature", forged_png(1, 1)[8..].to_vec(), false),
        ("truncated", forged_png(1, 1)[..20].to_vec(), false),
    ]
}

/// The header cases `admit` judges otherwise than it must, by name.
fn misjudged(admit: fn(&[u8]) -> Option<(u32, u32)>) -> Vec<&'static str> {
    header_cases()
        .into_iter()
        .filter(|(_, png, want)| admit(png).is_some() != *want)
        .map(|(name, _, _)| name)
        .collect()
}

/// A header whose IHDR claims more than `MAX_SOURCE_PIXELS` is refused
/// before the decoder allocates, and decoding it returns `None` at once.
#[test]
fn huge_ihdr_dimensions_are_refused_before_allocation() {
    assert_eq!(misjudged(admitted_header), Vec::<&str>::new());
    let start = std::time::Instant::now();
    for (w, h) in [(u32::MAX, u32::MAX), (1 << 20, 1 << 20), (u32::MAX, 1)] {
        assert!(decode_png_bytes(forged_png(w, h)).is_none(), "{w}×{h}");
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    let decoded = decode_png_bytes(tiny_rgba_png([10, 20, 30, 255])).expect("decodes");
    assert_eq!((decoded.width, decoded.height), (1, 1));
    assert_eq!(decoded.rgba, [10, 20, 30, 255]);
    assert_eq!(decoded.at(5, 5), Rgb(10, 20, 30));
}

/// Seed: a header check that reads the dimensions and admits any of them.
#[test]
fn seeded_an_unbounded_header_check_is_refused() {
    fn any_size(png: &[u8]) -> Option<(u32, u32)> {
        let width = u32::from_be_bytes(png.get(16..20)?.try_into().ok()?);
        let height = u32::from_be_bytes(png.get(20..24)?.try_into().ok()?);
        Some((width, height))
    }
    assert_eq!(
        misjudged(any_size),
        [
            "one row over the cap",
            "u32::MAX square",
            "wide and short",
            "zero width",
            "no signature"
        ]
    );
}

fn companion(sources: &[&str]) -> TerminalCompanion {
    let mut companion = TerminalCompanion::default();
    for (node, src) in sources.iter().enumerate() {
        companion.nodes.insert(
            node as u32,
            TerminalNodeMeta {
                image_source: Some((*src).to_owned()),
                ..TerminalNodeMeta::default()
            },
        );
    }
    companion
}

fn frame(bytes: usize) -> Decoded {
    Decoded {
        width: 1,
        height: (bytes / 4) as u32,
        rgba: vec![255; bytes],
        png: Vec::new(),
    }
}

fn kept(images: &Images) -> Vec<&str> {
    let mut kept: Vec<&str> = images.by_path.keys().map(String::as_str).collect();
    kept.sort();
    kept
}

/// What the caches `make(byte_limit, entry_limit)` builds get wrong: sources
/// beyond those shown are bounded by entries and bytes, the least recently
/// used evicted first, and a source a node shows is kept.
fn eviction_problems(make: fn(usize, usize) -> Images) -> Vec<&'static str> {
    let mut problems = Vec::new();
    let mut images = make(1 << 20, 3);
    for src in ["a", "b", "c", "d", "e"] {
        images.load_companion_with(&companion(&[src]), |_| Some(frame(64)));
    }
    if kept(&images) != ["c", "d", "e"] {
        problems.push("entry cap");
    }
    // `c` is used again, so `d` is the oldest when `f` arrives.
    images.load_companion_with(&companion(&["c"]), |_| None);
    images.load_companion_with(&companion(&["f"]), |_| Some(frame(64)));
    if kept(&images) != ["c", "e", "f"] {
        problems.push("least recently used");
    }
    // Three 400-byte frames (each with its one-byte name) do not fit in
    // 1000 bytes; a shown source over the budget alone is kept.
    let mut images = make(1000, 100);
    for src in ["x", "y", "z"] {
        images.load_companion_with(&companion(&[src]), |_| Some(frame(400)));
    }
    if images.cached() != (802, 2) {
        problems.push("byte cap");
    }
    images.load_companion_with(&companion(&["big"]), |_| Some(frame(4000)));
    if images.cached().1 != 1 || images.get(0).is_none() {
        problems.push("a shown source alone");
    }
    if images.cached().0 != images.by_path.values().map(|e| e.bytes).sum::<usize>() {
        problems.push("byte count");
    }
    problems
}

#[test]
fn the_image_cache_evicts_the_least_recently_used_unshown_source() {
    assert_eq!(eviction_problems(Images::with_limits), Vec::<&str>::new());
    let mut bounded = Images::default();
    for i in 0..300 {
        bounded.load_companion_with(&companion(&[&format!("s{i}")]), |_| Some(frame(4)));
    }
    assert_eq!(bounded.cached().1, MAX_CACHE_ENTRIES);
}

/// Seed: a cache whose limits are never reached, as before.
#[test]
fn seeded_an_unbounded_cache_is_refused() {
    assert_eq!(
        eviction_problems(|_, _| Images::with_limits(usize::MAX, usize::MAX)),
        [
            "entry cap",
            "least recently used",
            "byte cap",
            "a shown source alone"
        ]
    );
}

/// Reads `inner`, counting the bytes it hands out.
struct Counting<R> {
    inner: R,
    read: usize,
}

impl<R: std::io::Read> std::io::Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n;
        Ok(n)
    }
}

/// What a file reader `read(file, len)` gets wrong: a file over
/// `MAX_PNG_FILE_BYTES` is not read at all, a refused header is read alone,
/// a file longer than its length said stops one byte past the cap, and a
/// small PNG is read whole.
fn file_problems(read: fn(&mut dyn std::io::Read, u64) -> Option<Vec<u8>>) -> Vec<&'static str> {
    use std::io::Read as _;
    let mut problems = Vec::new();
    let max = MAX_PNG_FILE_BYTES as usize;
    let body = |png: Vec<u8>, extra: usize| {
        let reader = std::io::Cursor::new(png).chain(std::io::repeat(0).take(extra as u64));
        Counting {
            inner: reader,
            read: 0,
        }
    };
    let mut over = body(forged_png(1, 1), max);
    if read(&mut over, (max + 1) as u64).is_some() || over.read > 0 {
        problems.push("a file over the cap is read");
    }
    let mut huge = body(forged_png(u32::MAX, u32::MAX), 1 << 20);
    if read(&mut huge, (1 << 20) + 57).is_some() || huge.read > PNG_HEAD_BYTES {
        problems.push("a refused header's body is read");
    }
    let mut bad_ihdr = forged_png(1, 1);
    bad_ihdr[8..12].copy_from_slice(&14u32.to_be_bytes());
    let mut bad_len = body(bad_ihdr, 1 << 20);
    if read(&mut bad_len, (1 << 20) + 57).is_some() || bad_len.read > PNG_HEAD_BYTES {
        problems.push("an invalid IHDR length's body is read");
    }
    let mut lying = body(forged_png(1, 1), max);
    if read(&mut lying, 1000).is_some() || lying.read > max + 1 {
        problems.push("a file longer than its length said is read past the cap");
    }
    let tiny = tiny_rgba_png([1, 2, 3, 4]);
    if read(&mut body(tiny.clone(), 0), tiny.len() as u64) != Some(tiny) {
        problems.push("a small PNG is not read whole");
    }
    problems
}

/// A PNG file is read within `MAX_PNG_FILE_BYTES`, its header checked
/// before the rest is read; and through the real file system, an oversized
/// or forged file on disk is refused and a real PNG decodes.
#[test]
fn a_png_file_is_read_within_bounds_and_its_header_first() {
    assert_eq!(file_problems(read_png), Vec::<&str>::new());
    let dir = std::env::temp_dir().join(format!("exact-terminal-png-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    std::fs::write(path("tiny.png"), tiny_rgba_png([10, 20, 30, 255])).unwrap();
    let decoded = decode_png(&path("tiny.png")).expect("a real PNG decodes");
    assert_eq!(decoded.rgba, [10, 20, 30, 255]);
    // Sparse files: their length is set, and nothing is written past the header.
    for (name, png, len) in [
        ("over.png", tiny_rgba_png([0; 4]), MAX_PNG_FILE_BYTES + 1),
        (
            "forged.png",
            forged_png(1 << 20, 1 << 20),
            MAX_PNG_FILE_BYTES,
        ),
    ] {
        let file = std::fs::File::create(path(name)).unwrap();
        std::io::Write::write_all(&mut &file, &png).unwrap();
        file.set_len(len).unwrap();
        let start = std::time::Instant::now();
        assert!(decode_png(&path(name)).is_none(), "{name}");
        assert!(
            start.elapsed() < std::time::Duration::from_secs(5),
            "{name}"
        );
    }
    assert!(decode_png(&path("absent.png")).is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Seed: the reader as it was, the whole file read before any check.
#[test]
fn seeded_a_reader_that_reads_the_whole_file_is_refused() {
    fn whole(file: &mut dyn std::io::Read, _len: u64) -> Option<Vec<u8>> {
        let mut png = Vec::new();
        file.read_to_end(&mut png).ok()?;
        Some(png)
    }
    assert_eq!(
        file_problems(whole),
        [
            "a file over the cap is read",
            "a refused header's body is read",
            "an invalid IHDR length's body is read",
            "a file longer than its length said is read past the cap"
        ]
    );
}

/// The cached sources that did not decode, by name.
fn failed(images: &Images) -> Vec<&str> {
    kept(images)
        .into_iter()
        .filter(|s| s.starts_with("missing"))
        .collect()
}

/// What `evict` gets wrong, and the entries it visited, when `n` mounted
/// sources disappear at once. Frame one mounts `s0`..`s{n-1}`; frame two
/// mounts `s0`..`s9` and three files that do not decode; then the entry
/// limit is 32, so the least recently used of the rest go at once; then no
/// node shows anything, so the failures go and the images stay.
fn bulk_eviction(n: usize, evict: fn(&mut Images)) -> (Vec<&'static str>, usize) {
    let mut problems = Vec::new();
    let mut images = Images::with_limits(usize::MAX, usize::MAX);
    let names: Vec<String> = (0..n).map(|i| format!("s{i:05}")).collect();
    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    images.load_companion_with(&companion(&all), |_| Some(frame(4)));
    let mut second: Vec<&str> = all[..10].to_vec();
    second.extend(["missing-0.png", "missing-1.png", "missing-2.png"]);
    images.load_companion_with(&companion(&second), |_| None);
    images.entry_limit = 32;
    images.visited = 0;
    evict(&mut images);
    let visited = images.visited;
    let recent = all[..10].iter().all(|s| images.by_path.contains_key(*s));
    if images.cached().1 != 32 || !recent || failed(&images).len() != 3 {
        problems.push("bulk eviction");
    }
    images.by_node.clear();
    evict(&mut images);
    if !failed(&images).is_empty() || images.cached().1 != 29 {
        problems.push("failures kept unshown");
    }
    if images.cached().0 != images.by_path.values().map(|e| e.bytes).sum::<usize>() {
        problems.push("byte count");
    }
    (problems, visited)
}

/// Cost law: evicting after a frame visits at most twice the entries cached
/// before it (one pass, then the unshown candidates once, sorted once),
/// whatever number go, at 256 and 2048 sources.
#[test]
fn many_mounted_sources_disappearing_at_once_are_evicted_in_one_pass() {
    for n in [256, 2048] {
        let (problems, visited) = bulk_eviction(n, |images| images.evict(true));
        assert_eq!(problems, Vec::<&str>::new(), "{n}");
        assert!(visited <= 2 * (n + 3), "{n} sources: {visited} visits");
        eprintln!("{n} sources: {visited} visits");
    }
    // An unchanged refresh_live under budget skips eviction and visits zero cached entries.
    let mut images = Images::with_limits(usize::MAX, usize::MAX);
    images.load_companion_with(&companion(&["live://a", "live://b"]), |_| Some(frame(4)));
    images.visited = 0;
    assert!(!images.refresh_live(|_| None));
    assert_eq!(images.visited, 0);
}

/// Seed: eviction as it was, the shown set and the oldest unshown source
/// found again per victim, and unshown failures kept.
#[test]
fn seeded_an_eviction_per_victim_is_refused() {
    fn per_victim(images: &mut Images) {
        while images.cached_bytes > images.byte_limit || images.by_path.len() > images.entry_limit {
            let shown: HashSet<&String> = images.by_node.values().collect();
            images.visited += images.by_node.len() + images.by_path.len();
            let victim = (images.by_path.iter())
                .filter(|(src, _)| !shown.contains(src))
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(src, _)| src.clone());
            let Some(victim) = victim else {
                break;
            };
            if let Some(old) = images.by_path.remove(&victim) {
                images.cached_bytes = images.cached_bytes.saturating_sub(old.bytes);
            }
        }
    }
    for n in [256, 2048] {
        let (problems, visited) = bulk_eviction(n, per_victim);
        assert_eq!(problems, ["failures kept unshown"], "{n}");
        assert!(visited > 2 * (n + 3), "{n} sources: {visited} visits");
        eprintln!("seeded, {n} sources: {visited} visits");
    }
}
