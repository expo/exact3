//! The breaker is linked only where a product selects it (LLP 1186 §5.7,
//! P9): the link maps of three release products on this host, and of one
//! built for a platform that is not Apple's.
#![cfg(target_os = "macos")]
use std::{collections::BTreeMap, env, fs, path::Path, process::Command};

/// The live symbols of an Apple link map: each one's bytes and name, and
/// the bytes of each crate's objects.
struct Map {
    names: Vec<String>,
    crates: BTreeMap<String, usize>,
    total: usize,
}

fn read(path: &Path) -> Map {
    let map = String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned();
    let (objects, rest) = map.split_once("# Sections:").expect("a link map");
    let (_, symbols) = rest.split_once("# Symbols:").expect("a link map");
    let live = symbols.split("# Dead Stripped Symbols:").next().unwrap();
    // `[ 9] …/product-<hash>.<crate>-<hash>.<crate>.<hash>-cgu.0.rcgu.o`
    let crate_of = |line: &str| {
        let (index, path) = line.strip_prefix('[')?.split_once(']')?;
        let object = path.rsplit('/').next()?;
        let name = object.split('.').nth(1)?.rsplit_once('-')?.0;
        Some((index.trim().parse::<usize>().ok()?, name.to_string()))
    };
    let objects: BTreeMap<_, _> = objects.lines().filter_map(crate_of).collect();
    let mut out = Map {
        names: vec![],
        crates: BTreeMap::new(),
        total: 0,
    };
    for line in live.lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(_), Some(size), Some(rest)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let Ok(size) = usize::from_str_radix(size.trim().trim_start_matches("0x"), 16) else {
            continue;
        };
        let Some((index, name)) = rest.trim_start_matches('[').split_once(']') else {
            continue;
        };
        out.total += size;
        if let Some(name) = index.trim().parse().ok().and_then(|i| objects.get(&i)) {
            *out.crates.entry(name.clone()).or_default() += size;
        }
        out.names.push(name.trim().to_string());
    }
    assert!(
        out.total > 100_000 && out.names.len() > 500,
        "{}",
        path.display()
    );
    out
}

impl Map {
    fn mentions(&self, token: &str) -> usize {
        self.names
            .iter()
            .filter(|name| name.contains(token))
            .count()
    }
    fn bytes(&self, name: &str) -> usize {
        self.crates.get(name).copied().unwrap_or(0)
    }
}

/// The engine's line breaking, by the paths in its symbols' names: the
/// UAX #14 machine and its class table, the bidi resolver and its tables,
/// the itemizer, the grapheme tables and the line job.
const ENGINE: [&str; 8] = [
    "exact_text9linebreak",
    "exact_text4bidi",
    "exact_text7itemize",
    "7LineJob",
    "8Prepared",
    "LINE_BREAK_",
    "exact_text_tables8gen_bidi",
    "exact_text_tables12gen_grapheme",
];
/// The typesetter adapter: its module, and the Core Text call only it makes.
const ADAPTER: [&str; 2] = [
    "exact_text_coretext10typesetter",
    "CTTypesetterSuggestLineBreakWithOffset",
];

fn build(target: &Path, name: &str, triple: Option<&str>) -> std::path::PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let map = target.join(format!("{name}.{}.map", triple.unwrap_or("host")));
    let mut cargo = Command::new(env!("CARGO"));
    cargo.current_dir(workspace).args([
        "rustc",
        "--release",
        "-p",
        "exact-text-coretext",
        "--example",
        name,
    ]);
    if let Some(triple) = triple {
        cargo.args(["--target", triple]);
    }
    let flag = if triple.is_some() {
        "--Map="
    } else {
        "-Wl,-map,"
    };
    cargo
        .args(["--", "-C", "strip=none", "-C"])
        .arg(format!("link-arg={flag}{}", map.display()));
    let output = cargo.output().unwrap();
    assert!(
        output.status.success(),
        "{cargo:?}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    map
}

#[test]
#[ignore = "hourly: builds four release products and reads their link maps"]
fn a_product_links_only_the_breaker_it_selects() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(
        env::var_os("CARGO_TARGET_DIR")
            .as_deref()
            .unwrap_or("target".as_ref()),
    );
    let target = fs::canonicalize(target).unwrap().join("release/examples");
    fs::create_dir_all(&target).unwrap();
    let [base, platform, engine] = ["product_base", "product_platform", "product_engine"]
        .map(|name| read(&build(&target, name, None)));
    for name in ["product_base", "product_platform", "product_engine"] {
        assert!(Command::new(target.join(name)).status().unwrap().success());
    }
    // A product that selects the platform's breaker links the adapter and
    // none of the engine's line breaking.
    for token in ADAPTER {
        assert!(platform.mentions(token) > 0, "{token}");
        assert_eq!(engine.mentions(token), 0, "{token}");
        assert_eq!(base.mentions(token), 0, "{token}");
    }
    // A product that selects the engine links the engine and none of the
    // adapter; the shaper under it calls Core Text for its lines.
    for token in ENGINE {
        assert!(engine.mentions(token) > 0, "{token}");
        assert_eq!(platform.mentions(token), 0, "{token}");
        assert_eq!(base.mentions(token), 0, "{token}");
    }
    assert!(engine.mentions("CTTypesetterCreateLineWithOffset") > 0);
    assert_eq!(base.mentions("CTTypesetter"), 0);
    // A product on a platform that is not Apple's links nothing of this
    // package, whichever breaker it selects.
    let other = build(&target, "product_engine", Some("wasm32-unknown-unknown"));
    let other = fs::read_to_string(other).unwrap();
    assert!(other.contains("exact_text") && other.contains("linebreak"));
    for token in [
        "exact_text_coretext",
        "CTTypesetter",
        "CTFont",
        "CTLine",
        "CFString",
    ] {
        assert!(!other.contains(token), "{token}");
    }
    // What each selection costs over a product with no breaker, in bytes of
    // live symbols.
    for (name, map) in [("platform", &platform), ("engine", &engine)] {
        let crates = [
            "exact_text_coretext",
            "exact_text_typeset",
            "exact_text",
            "exact_text_tables",
            "exact_layout",
        ];
        let parts: Vec<_> = crates
            .iter()
            .map(|c| format!("{c} {}", map.bytes(c)))
            .collect();
        println!(
            "{name}: {} bytes over the base product; {}",
            map.total - base.total,
            parts.join(", ")
        );
    }
    assert!(platform.total < engine.total);
    assert_eq!(platform.bytes("exact_layout_unit"), 0);
}

/// Seed: the reading that finds the adapter in the product that selects it
/// finds it in a map that should not hold it.
#[test]
fn seeded_a_map_that_holds_the_other_breaker_is_refused() {
    let dir = env::temp_dir().join(format!("exact-text-coretext-linked-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("seeded.map");
    let mut rows = String::from("# Object files:\n[  0] linker synthesized\n[  1] /t/p-0.exact_text_coretext-0123456789abcdef.exact_text_coretext.0-cgu.0.rcgu.o\n# Sections:\n# Symbols:\n");
    for i in 0..600 {
        rows.push_str(&format!(
            "0x{:08X}\t0x00000100\t[  1] _filler{i}\n",
            i * 256
        ));
    }
    rows.push_str(
        "0x10000000\t0x00000040\t[  1] __RNvNtCs0_19exact_text_coretext10typesetter4wrap\n",
    );
    rows.push_str("# Dead Stripped Symbols:\n<<dead>>\t0x00000040\t[  1] __RNvNtCs0_10exact_text9linebreak3css\n");
    fs::write(&path, rows).unwrap();
    let map = read(&path);
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(map.mentions(ADAPTER[0]), 1);
    assert_eq!(map.bytes("exact_text_coretext"), 600 * 256 + 64);
    // A symbol the linker stripped is not linked.
    assert_eq!(map.mentions(ENGINE[0]), 0);
}
