//! Which executor a native game links (LLP 1187 D1). Wharf's Metal example,
//! built as a product on a Mac is, without the host's wgpu screen, links the
//! Metal executor and no symbol of wgpu under any name, read from every kept
//! symbol's object file and mangled name. The default entry's driver
//! (`tests/driver/default_entry.rs`), which is Wharf through `run` and is built with
//! that screen, holds both executors, to choose between at start, and is
//! refused as a Metal binary. Read from the linker's map of each build in
//! release, in a target directory of its own (this process holds the
//! workspace's), with each binary's bytes, its bytes stripped and the crates
//! that give it most. The maps are read the same on every Mac. Then each
//! product runs, and its outcome is the one documented for what the Metal
//! executor makes of this Mac, of three: an Apple GPU, where both draw from
//! the bundle beside them the picture wgpu draws, on the Metal executor; a
//! GPU that is not Apple's, where the product with the Metal screen alone
//! refuses it by name and the product with both stays on wgpu and names it;
//! and no device, where the first refuses with the executor's refusal and
//! the second stays on wgpu with it. Ignored by default:
//! `cargo test -p exact-game-native --test links -- --ignored --nocapture`.
#![cfg(target_os = "macos")]
mod bundle;
mod common;

use exact_gpu_device::Capabilities;
use std::path::PathBuf;
use std::process::Command;

type Check = Result<(), String>;

/// Where the examples are built: a directory of this workspace's target.
fn target() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/links")
}

/// `example`'s map, the symbols the linker kept in it, and the binary Cargo
/// reported, copied aside: built with the host's wgpu screen (its default
/// features) or without it.
fn linked(example: &str, wgpu: bool) -> Result<(String, String, PathBuf), String> {
    let built = format!("{example}{}", ["-alone", ""][usize::from(wgpu)]);
    let map = target().join(format!("{built}.map"));
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml");
    let helper = manifest.with_file_name("scripts").join("artifact.mjs");
    let out = Command::new("bun")
        .arg(helper)
        .args(["--name", example, "--kind", "example", "--executable", "--"])
        .args([
            "rustc",
            "--release",
            "-j",
            "4",
            "-p",
            "exact-game-native",
            "--example",
            example,
        ])
        .args((!wgpu).then_some("--no-default-features"))
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--target-dir")
        .arg(target())
        .arg("--")
        .arg(format!("-Clink-arg=-Wl,-map,{}", map.display()))
        .output()
        .map_err(|e| format!("building {example}: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let text = std::fs::read(&map).map_err(|e| format!("{}: {e}", map.display()))?;
    // C strings in the map are bytes of their own.
    let text = String::from_utf8_lossy(&text);
    // Only the symbols kept: the map lists those stripped after them.
    let kept = text
        .split("# Symbols:")
        .nth(1)
        .and_then(|s| s.split("# Dead Stripped Symbols:").next())
        .ok_or("the map lists no symbols")?
        .to_string();
    let path = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    // The next build of the example, with the other screens, replaces it.
    let binary = target().join(format!("{built}.bin"));
    std::fs::copy(path.trim_end(), &binary).map_err(|e| format!("{}: {e}", binary.display()))?;
    Ok((text.into_owned(), kept, binary))
}

/// The binary's bytes with its symbols stripped.
fn stripped(binary: &std::path::Path) -> u64 {
    let bare = binary.with_extension("stripped");
    let mut strip = Command::new("strip");
    let status = strip.arg("-o").arg(&bare).arg(binary).status();
    let status = status.expect("strip runs");
    assert!(status.success(), "strip refused {}", binary.display());
    bare.metadata().unwrap().len()
}

/// The crate an object file of the map is: its archive's name, or its own,
/// without the hash.
fn crate_of(object: &str) -> &str {
    let name = object.strip_prefix("lib").unwrap_or(object);
    let end = name.find(['-', '.', '(']).unwrap_or(name.len());
    &name[..end]
}

/// The bytes each crate's kept symbols take, the largest first.
fn largest(map: &str, symbols: &str, count: usize) -> String {
    let objects = objects(map);
    let mut bytes = std::collections::BTreeMap::<&str, u64>::new();
    for line in symbols.lines() {
        let mut fields = line.split('\t');
        let size = fields.nth(1).and_then(|s| s.trim().strip_prefix("0x"));
        let index = fields
            .next()
            .and_then(|f| f.trim().strip_prefix('[')?.split(']').next())
            .and_then(|i| i.trim().parse::<usize>().ok());
        if let (Some(size), Some(index)) = (size, index) {
            let object = objects.get(&index).map(String::as_str).unwrap_or("");
            *bytes.entry(crate_of(object)).or_default() +=
                u64::from_str_radix(size, 16).unwrap_or(0);
        }
    }
    let mut bytes: Vec<_> = bytes.into_iter().collect();
    bytes.sort_by_key(|(name, size)| (std::cmp::Reverse(*size), *name));
    let named = |(name, size): &(&str, u64)| format!("{name} {size}");
    let largest: Vec<_> = bytes.iter().take(count).map(named).collect();
    largest.join(", ")
}

#[test]
fn a_crates_bytes_are_its_kept_symbols() {
    let objects = [
        (1, "/t/deps/libnaga-1f.rlib(naga-1f.naga.2.rcgu.o)"),
        (
            2,
            "/t/deps/libexact_gpu_metal-2e.rlib(exact_gpu_metal-2e.cgu.o)",
        ),
        (3, "/t/examples/wharf_metal-3d.wharf.cgu.o"),
    ];
    let symbols = [(1, "_a"), (2, "_b"), (1, "_c"), (3, "_d")];
    let (map, symbols) = map_of(&objects, &symbols);
    assert_eq!(
        largest(&map, &symbols, 2),
        "naga 32, exact_gpu_metal 16",
        "{symbols}"
    );
    assert_eq!(crate_of("wharf_metal-3d.wharf.cgu.o"), "wharf_metal");
}

/// The crate whose code a mangled Rust symbol is: its path's root, the first
/// crate in it. A generic of another crate instantiated with this one's types,
/// or a literal the linker merged, is not this crate's code.
fn root(symbol: &str) -> Option<&str> {
    let path = symbol.trim_start_matches('_').strip_prefix('R')?;
    let at = path.find('C')?;
    let mut rest = &path[at + 1..];
    if let Some(after) = rest.strip_prefix('s') {
        rest = &after[after.find('_')? + 1..];
    }
    let digits = rest.find(|c: char| !c.is_ascii_digit())?;
    let len: usize = rest[..digits].parse().ok()?;
    rest.get(digits..digits + len)
}

#[test]
fn a_symbol_is_its_root_crates() {
    let own = "__RNvMs_NtCs90U8edS3wE1_15exact_gpu_metal6window4next";
    let instance = "__RNvMsn_NtCs6SjEax68zxx_5alloc4syncINtB5_3ArcNtCs90U8edS3wE1_15exact_gpu_metal4LinkE9drop_slowCs90U8edS3wE1_15exact_gpu_metal";
    assert_eq!(root(own), Some("exact_gpu_metal"));
    assert_eq!(root(instance), Some("alloc"));
    assert_eq!(root("literal string: exact_gpu_metal"), None);
}

/// Functions defined by crate `name` that the linker kept.
fn of(symbols: &str, name: &str) -> usize {
    fn symbol(line: &str) -> &str {
        line.split("] ").nth(1).map(str::trim).unwrap_or("")
    }
    symbols
        .lines()
        .filter(|l| root(symbol(l)) == Some(name))
        .count()
}

/// Of these, wgpu's Metal backend's.
fn of_hal_metal(symbols: &str) -> usize {
    symbols
        .lines()
        .filter(|l| l.contains("8wgpu_hal5metal") && l.contains("] __R"))
        .count()
}

/// The map's object files by index: each one's file name, an archive's with
/// its member (`libwgpu_hal-….rlib(wgpu_hal-….o)`), and none of its directory.
fn objects(map: &str) -> std::collections::BTreeMap<usize, String> {
    let section = map
        .split("# Object files:")
        .nth(1)
        .and_then(|s| s.split("# Sections:").next())
        .unwrap_or("");
    section
        .lines()
        .filter_map(|line| {
            let (index, path) = line.trim().strip_prefix('[')?.split_once(']')?;
            let path = path.trim();
            let name = match path.rfind('(') {
                Some(open) if path.ends_with(')') => {
                    let archive = path[..open].rsplit('/').next().unwrap_or("");
                    format!("{archive}{}", &path[open..])
                }
                _ => path.rsplit('/').next().unwrap_or("").to_string(),
            };
            Some((index.trim().parse().ok()?, name))
        })
        .collect()
}

/// Every kept symbol of wgpu's, under any name: one from an object file or
/// archive of a crate named for wgpu or naga (`wgpu`, `wgpu_core`, `wgpu_hal`,
/// `wgpu_types`, `naga`, `exact_gpu_wgpu`, …), C and legacy symbols with it,
/// and one wherever it was compiled whose mangled name (v0 or legacy) names
/// such a crate, a generic of it instantiated in the binary's own code with it.
fn wgpu_contributions(map: &str, symbols: &str) -> Vec<String> {
    let objects = objects(map);
    let named = |name: &str| name.contains("wgpu") || name.contains("naga");
    let mut found = vec![];
    for line in symbols.lines() {
        let Some((file, name)) = line.split_once("] ") else {
            continue;
        };
        let Some(index) = file
            .rsplit('[')
            .next()
            .and_then(|i| i.trim().parse::<usize>().ok())
        else {
            continue;
        };
        let object = objects.get(&index).map(String::as_str).unwrap_or("");
        let name = name.trim();
        // A literal the linker coalesces by content (a C string, an 8-byte
        // constant) is kept once, attributed to whichever object gave it first:
        // its bytes are every object's that had them, and no code.
        let coalesced = name.starts_with("literal string:") || name.ends_with("-byte-literal");
        let mangled = name.starts_with('_');
        if (named(object) && !coalesced) || (mangled && named(name)) {
            found.push(format!("{name} in {object}"));
        }
    }
    found
}

#[test]
fn every_object_file_is_named_with_its_archive_and_no_directory() {
    let map = "# Object files:\n[  0] linker synthesized\n[  1] /work/wgpu-tree/libexact_gpu_metal.rlib(exact_gpu_metal.x.rcgu.o)\n[  2] /work/wgpu-tree/wharf_metal-1.cgu.o\n# Sections:\n";
    let objects = objects(map);
    assert_eq!(
        objects[&1],
        "libexact_gpu_metal.rlib(exact_gpu_metal.x.rcgu.o)"
    );
    assert_eq!(objects[&2], "wharf_metal-1.cgu.o");
}

/// A binary on the Metal screen: the Metal executor and no wgpu.
fn on_metal(map: &str, symbols: &str) -> Check {
    let metal = of(symbols, "exact_gpu_metal");
    let wgpu = wgpu_contributions(map, symbols);
    match (metal > 0, &wgpu[..]) {
        (true, []) => Ok(()),
        _ => Err(format!(
            "a Metal binary links {metal} Metal executor functions and {} symbols of wgpu: {:?}",
            wgpu.len(),
            &wgpu[..wgpu.len().min(4)]
        )),
    }
}

/// A map whose objects are `objects` and whose kept symbols are `symbols`, each
/// `(object index, name)`.
#[cfg(test)]
fn map_of(objects: &[(usize, &str)], symbols: &[(usize, &str)]) -> (String, String) {
    let objects: String = objects
        .iter()
        .map(|(i, p)| format!("[{i:3}] {p}\n"))
        .collect();
    let symbols: String = symbols
        .iter()
        .map(|(i, n)| format!("0x100000000\t0x00000010\t[{i:3}] {n}\n"))
        .collect();
    (format!("# Object files:\n{objects}# Sections:\n"), symbols)
}

/// The Metal executor's own function, with a contribution of wgpu beside it:
/// from wgpu_types's archive, data of a wgpu archive, a legacy-mangled
/// function of wgpu in the binary's object, a C symbol of a wgpu archive and a
/// generic of wgpu_naga_bridge; each is refused, and the executor alone, or
/// with a literal coalesced from a wgpu archive, passes.
#[test]
fn seeded_a_metal_binary_with_any_wgpu_contribution_is_refused() {
    let metal = (1, "__RNvMs_NtCs90U8edS3wE1_15exact_gpu_metal6window4next");
    let objects = [
        (
            1,
            "/t/deps/libexact_gpu_metal-1.rlib(exact_gpu_metal-1.cgu.o)",
        ),
        (2, "/t/deps/libwgpu_types-2.rlib(wgpu_types-2.cgu.o)"),
        (3, "/t/examples/wharf_metal-3.cgu.o"),
        (4, "/t/deps/libwgpu_hal-4.rlib(wgpu_hal-4.cgu.o)"),
    ];
    let (map, alone) = map_of(&objects, &[metal]);
    on_metal(&map, &alone).unwrap();
    let literal = (2, "8-byte-literal");
    let (map, coalesced) = map_of(&objects, &[metal, literal]);
    on_metal(&map, &coalesced).unwrap();
    for (what, symbol) in [
        ("wgpu_types's archive", (2, "__RNvCs1_10wgpu_types4mask")),
        ("data of a wgpu archive", (4, "_wgpu_hal_table")),
        (
            "a legacy symbol",
            (3, "__ZN4wgpu5Queue6submit17h0123456789abcdefE"),
        ),
        ("a C symbol of a wgpu archive", (4, "_wgpu_hal_c_shim")),
        (
            "a generic of a wgpu crate",
            (3, "__RINvCs1_5alloc4dropNtCs2_16wgpu_naga_bridge5StateE"),
        ),
    ] {
        let (map, mixed) = map_of(&objects, &[metal, symbol]);
        let refusal = on_metal(&map, &mixed).unwrap_err();
        assert!(refusal.contains("1 symbols of wgpu"), "{what}: {refusal}");
    }
}

/// A binary on the host's default entry with both screens: both executors.
fn on_both(symbols: &str) -> Check {
    let (metal, wgpu) = (
        of(symbols, "exact_gpu_metal"),
        of(symbols, "exact_gpu_wgpu"),
    );
    match metal > 0 && wgpu > 0 {
        true => Ok(()),
        false => Err(format!(
            "a binary with both screens links {metal} Metal executor functions and {wgpu} of the wgpu executor"
        )),
    }
}

#[test]
fn seeded_a_binary_with_one_executor_read_as_holding_both_is_refused() {
    let metal = (1, "__RNvMs_NtCs90U8edS3wE1_15exact_gpu_metal6window4next");
    let wgpu = (2, "__RNvMs_NtCs1_14exact_gpu_wgpu6device4show");
    let objects = [
        (
            1,
            "/t/deps/libexact_gpu_metal-1.rlib(exact_gpu_metal-1.cgu.o)",
        ),
        (
            2,
            "/t/deps/libexact_gpu_wgpu-2.rlib(exact_gpu_wgpu-2.cgu.o)",
        ),
    ];
    on_both(&map_of(&objects, &[metal, wgpu]).1).unwrap();
    let refusal = on_both(&map_of(&objects, &[metal]).1).unwrap_err();
    assert!(refusal.contains("0 of the wgpu executor"), "{refusal}");
    let refusal = on_both(&map_of(&objects, &[wgpu]).1).unwrap_err();
    assert!(
        refusal.contains("links 0 Metal executor functions"),
        "{refusal}"
    );
}

/// Which product ran: built with the Metal screen alone, or with both.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Product {
    MetalAlone,
    Both,
}

/// What the Metal executor makes of a Mac: a device on an Apple GPU, which it
/// is admitted on; a device on a GPU that is not Apple's, which it names; or
/// no device, with its refusal.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mac {
    Apple,
    Other,
    NoDevice,
}

const MACS: [Mac; 3] = [Mac::Apple, Mac::Other, Mac::NoDevice];

/// What a product's held run left: whether it ended well, what it logged, and
/// the picture it wrote.
struct Ran {
    ended: bool,
    logged: String,
    picture: Option<Vec<u8>>,
}

const STAYS: &str = "the host stays on wgpu";
const NOT_APPLES: &str = "is not Apple's, and the Metal executor is admitted on Apple GPUs";
const REFUSES: &str = "the Metal executor refuses this system (";
const BUILD: &str = "fix: build the game with the host's wgpu screen";

/// A product's documented outcome with its bundle beside it on each Mac,
/// against the picture wgpu draws. With the Metal screen alone it draws that
/// picture on an Apple GPU; a GPU that is not Apple's it refuses by name, and
/// a Mac the executor makes no device on with the executor's refusal, each on
/// its first line with the fix, drawing nothing and failing. With both it
/// draws that picture on every Mac, and the first line it logs says which
/// screen: the Metal executor's on an Apple GPU, and wgpu's on the others,
/// with the GPU's name or the executor's refusal as the cause.
fn outcome(product: Product, mac: Mac, ran: &Ran, reference: &[u8]) -> Check {
    let first = ran.logged.lines().next().unwrap_or("");
    let drew = ran.ended && ran.picture.as_deref() == Some(reference);
    let stayed = ran.logged.contains(STAYS);
    let failed = !ran.ended && ran.picture.is_none() && first.contains(BUILD);
    let held = match (product, mac) {
        (Product::MetalAlone, Mac::Apple) => drew && !stayed,
        (Product::MetalAlone, Mac::Other) => failed && first.contains(NOT_APPLES),
        (Product::MetalAlone, Mac::NoDevice) => failed && first.starts_with(REFUSES),
        (Product::Both, Mac::Apple) => {
            drew && !stayed && first.contains("runs on the Metal screen")
        }
        (Product::Both, Mac::Other) => drew && first.contains(NOT_APPLES) && first.ends_with(STAYS),
        (Product::Both, Mac::NoDevice) => {
            drew && first.starts_with(REFUSES) && first.ends_with(STAYS)
        }
    };
    match held {
        true => Ok(()),
        false => Err(format!(
            "{product:?} on a Mac that is {mac:?} to the Metal executor ended {}, with {} picture, and logged: {}",
            ran.ended,
            ["no", "another", "the reference's"]
                [usize::from(ran.picture.is_some()) + usize::from(drew)],
            ran.logged
        )),
    }
}

/// Each product's run on each Mac, forced: the line and the exit the host
/// leaves there, in the words its own forced starts hold
/// (`src/chosen/tests.rs`, `src/metal.rs`).
#[cfg(test)]
fn forced(product: Product, mac: Mac) -> Ran {
    let cause = match mac {
        Mac::Apple => String::new(),
        Mac::Other => format!("this Mac's GPU (Intel Iris Plus) {NOT_APPLES}"),
        Mac::NoDevice => format!("{REFUSES}no Metal device)"),
    };
    let (ended, logged) = match (product, mac) {
        (Product::MetalAlone, Mac::Apple) => (true, String::new()),
        (Product::MetalAlone, _) => (
            false,
            format!("{cause}; {BUILD} and start it with exact_game_native::run, which stays on wgpu on this Mac\n"),
        ),
        (Product::Both, Mac::Apple) => (true, "the host runs on the Metal screen (Apple M1)\n".into()),
        (Product::Both, _) => (true, format!("{cause}: {STAYS}\n")),
    };
    Ran {
        ended,
        logged,
        picture: ended.then(|| b"picture".to_vec()),
    }
}

/// Judges every product on every Mac, forced, and then the wrong outcomes:
/// each product's outcome on one Mac judged as another's, a stay that names
/// no cause, and another picture.
#[cfg(test)]
fn judged(judge: impl Fn(Product, Mac, &Ran, &[u8]) -> Check) -> Check {
    use Product::{Both, MetalAlone};
    for product in [MetalAlone, Both] {
        for mac in MACS {
            judge(product, mac, &forced(product, mac), b"picture")?;
        }
    }
    for product in [MetalAlone, Both] {
        for (mac, ran_on) in MACS
            .into_iter()
            .flat_map(|mac| MACS.map(|ran_on| (mac, ran_on)))
            .filter(|(mac, ran_on)| mac != ran_on)
        {
            if judge(product, mac, &forced(product, ran_on), b"picture").is_ok() {
                return Err(format!(
                    "{product:?}'s outcome on a Mac that is {ran_on:?} was passed on one that is {mac:?}"
                ));
            }
        }
    }
    let refused = |what: &str, product, mac, ran: Ran| match judge(product, mac, &ran, b"picture") {
        Err(_) => Ok(()),
        Ok(()) => Err(format!("{what} was passed")),
    };
    let silent = Ran {
        logged: format!("{STAYS}\n"),
        ..forced(Both, Mac::Other)
    };
    refused("a stay that names no cause", Both, Mac::Other, silent)?;
    for (product, mac) in [
        (MetalAlone, Mac::Apple),
        (Both, Mac::Apple),
        (Both, Mac::Other),
        (Both, Mac::NoDevice),
    ] {
        let other = Ran {
            picture: Some(b"another".to_vec()),
            ..forced(product, mac)
        };
        refused("another picture", product, mac, other)?;
    }
    Ok(())
}

#[test]
fn each_products_outcome_is_the_one_documented_for_what_the_executor_makes_of_the_mac() {
    judged(outcome).unwrap();
}

/// The rule that held one outcome for every Mac: a run that ends well, draws
/// the picture and logs no stay. It refuses both products where the GPU is
/// not Apple's, where each does what is documented.
#[test]
fn seeded_one_outcome_asked_of_every_gpu_is_refused() {
    let one =
        |product, _, ran: &Ran, reference: &[u8]| outcome(product, Mac::Apple, ran, reference);
    let refusal = judged(one).unwrap_err();
    assert!(
        refusal.contains("MetalAlone on a Mac that is Apple to the Metal executor ended false"),
        "{refusal}"
    );
}

/// The rule that kept two outcomes: a Mac the executor makes no device on,
/// read as one whose GPU is not Apple's. It refuses the product with the
/// Metal screen alone there, which prints the executor's refusal and names no
/// GPU, as documented.
#[test]
fn seeded_a_refusal_to_make_a_device_read_as_a_gpu_that_is_not_apples_is_refused() {
    let two = |product, mac, ran: &Ran, reference: &[u8]| {
        let read = [mac, Mac::Other][usize::from(mac == Mac::NoDevice)];
        outcome(product, read, ran, reference)
    };
    let refusal = judged(two).unwrap_err();
    assert!(
        refusal.contains("MetalAlone on a Mac that is Other to the Metal executor ended false")
            && refusal.contains("refuses this system (no Metal device)"),
        "{refusal}"
    );
}

#[test]
fn seeded_any_outcome_passed_is_refused() {
    let refusal = judged(|_, _, _, _| Ok(())).unwrap_err();
    assert!(
        refusal.contains(
            "MetalAlone's outcome on a Mac that is Other was passed on one that is Apple"
        ),
        "{refusal}"
    );
}

#[test]
#[ignore = "builds two binaries in release"]
fn each_build_links_its_executors_and_each_product_does_what_this_macs_gpu_asks() {
    let (metal_map, metal, metal_binary) = linked("wharf-metal", false).unwrap();
    let (both_map, both, both_binary) = linked("default-entry", true).unwrap();
    // The maps, read the same on every Mac.
    on_metal(&metal_map, &metal).unwrap();
    on_both(&both).unwrap();
    for (what, map, symbols, binary) in [
        (
            "wharf-metal without the wgpu screen",
            &metal_map,
            &metal,
            &metal_binary,
        ),
        (
            "the default entry's driver, with the wgpu screen",
            &both_map,
            &both,
            &both_binary,
        ),
    ] {
        println!(
            "{what}: {} bytes, {} stripped; {} Metal executor functions, {} wgpu executor functions, {} of its Metal backend, {} symbols of wgpu; largest: {}",
            binary.metadata().unwrap().len(),
            stripped(binary),
            of(symbols, "exact_gpu_metal"),
            of(symbols, "exact_gpu_wgpu"),
            of_hal_metal(symbols),
            wgpu_contributions(map, symbols).len(),
            largest(map, symbols, 6)
        );
    }
    // The seeds. The default entry's driver holds both executors, and is
    // refused as a Metal binary for the wgpu it links; the product, which
    // holds one, is refused as a binary with both.
    let refusal = on_metal(&both_map, &both).unwrap_err();
    assert!(!refusal.contains(" 0 symbols of wgpu"), "{refusal}");
    let refusal = on_both(&metal).unwrap_err();
    assert!(refusal.contains("0 of the wgpu executor"), "{refusal}");
    // A held run of sixty ticks that asks for its picture.
    let shot = |binary: &PathBuf| {
        let png = binary.with_extension("png");
        let _ = std::fs::remove_file(&png);
        let run = Command::new(binary)
            .args(["--held", "--ticks", "60", "--screenshot"])
            .arg(&png)
            .output()
            .unwrap();
        Ran {
            ended: run.status.success(),
            logged: String::from_utf8_lossy(&run.stderr).into_owned(),
            picture: std::fs::read(png).ok(),
        }
    };
    // With no bundle beside it the binary with both screens stays on wgpu on
    // every Mac, and says so first: its picture is the one wgpu draws.
    let path = metal_binary.with_file_name("wharf.shaders");
    let _ = std::fs::remove_file(&path);
    let bare = shot(&both_binary);
    let first = bare.logged.lines().next().unwrap_or("");
    assert!(
        bare.ended && first.contains("no shader bundle") && first.contains(STAYS),
        "with no bundle the default entry ended {}: {}",
        bare.ended,
        bare.logged
    );
    let reference = bare.picture.expect("the picture wgpu draws");
    assert!(reference.starts_with(b"\x89PNG"), "no picture was written");
    // Wharf's bundle beside the binaries copied aside, where each reads it.
    let start = exact_game_native::Start::new(exact_game_wharf::IDENTITY, Default::default());
    let start = start.seed(1).producers(exact_game_wharf::producers);
    let options = exact_game_native::Options::<exact_game_wharf::WharfGame> {
        title: "Wharf",
        start,
        bindings: None,
        size: [960.0, 540.0],
    };
    let bundle = bundle::bundle(&options, exact_game_wharf::producers, 60, "wharf");
    std::fs::write(&path, bundle).unwrap();
    // Each product's outcome on what the Metal executor makes of this Mac.
    let mac = match exact_game_native::metal::MetalDevice::new(Capabilities::BASE_INSTANCE) {
        Ok(device) if device.apple_gpu() => Mac::Apple,
        Ok(_) => Mac::Other,
        Err(_) => Mac::NoDevice,
    };
    println!("to the Metal executor this Mac is {mac:?}");
    outcome(Product::MetalAlone, mac, &shot(&metal_binary), &reference).unwrap();
    outcome(Product::Both, mac, &shot(&both_binary), &reference).unwrap();
}
