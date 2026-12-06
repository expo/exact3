//! Optional development decoders must not participate in core catalogue optimisation.
use std::{path::PathBuf, process::Command};

// Both catalogues instantiate the u32 visitor's error-message formatter. Its v0 mangling
// names `serde_core` and `contract` by crate disambiguators, base-62 hashes that differ by
// host, toolchain and Cargo's wrapper, so only they vary. Mach-O adds one leading underscore.
const U32_FORMATTER: [&str; 3] = [
    "_RNvXs_NtCs",
    "_10serde_core2deNtNvXs14_NtB4_5implsmNtB4_11Deserialize11deserialize16PrimitiveVisitorNtB4_8Expected3fmtCs",
    "_8contract",
];

#[derive(Default)]
struct Scan {
    input_rows: usize,
    input_bytes: usize,
    copied_bytes: usize,
    rows: usize,
    export: bool,
    probes: usize,
    roots: Vec<String>,
}
fn scan(symbols: &str, entry: &str) -> Scan {
    let mut result = Scan::default();
    result.input_bytes = symbols.len();
    result.input_rows = symbols.lines().inspect(|_| result.rows += 1).count();
    for symbol in symbols.lines() {
        result.rows += 1;
        result.probes += 1;
        result.export |= symbol.trim_start_matches('_') == entry;
        let mut contains = |pattern| {
            result.probes += 1;
            symbol.contains(pattern)
        };
        let decoder =
            contains("_8contract") && (contains("from_slice") || contains("PrimitiveVisitor"));
        let optional_root = decoder
            || contains("SelectionTable")
            // The style reader remains named when its decoder is inlined.
            || contains("11exact_style10read_trace");
        if decoder {
            result.probes += 1;
            if u32_formatter(object_name(symbol)) {
                continue;
            }
        }
        if optional_root {
            result.copied_bytes += symbol.len();
            result.roots.push(symbol.into());
        }
    }
    result
}
fn object_name(symbol: &str) -> &str {
    symbol.strip_prefix("__R").map_or(symbol, |_| &symbol[1..])
}
/// Whether `name` is the u32 formatter, with any two crate disambiguators.
fn u32_formatter(name: &str) -> bool {
    let [prefix, middle, suffix] = U32_FORMATTER;
    let hash = |text: &str| text.bytes().all(|byte| byte.is_ascii_alphanumeric());
    name.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .and_then(|rest| rest.split_once(middle))
        .is_some_and(|(serde, contract)| hash(serde) && hash(contract))
}
/// N symbol rows cost two visits and at most six probes each, with no retained state.
/// At most N roots copy at most B input bytes. The symbol tool reads each catalogue
/// once without sorting, and both real catalogues must supply exports. input-check's two
/// arguments are the session and development archives Cargo reported.
pub fn check() {
    let archives: Vec<PathBuf> = std::env::args_os().skip(1).map(Into::into).collect();
    let [session, development] = archives.as_slice() else {
        panic!("input-check takes the session and development archives Cargo reported; run exact-apple-tool test host");
    };
    let mut observations = Vec::new();
    for (name, archive, seed) in [
        ("session", session, false),
        ("development", development, true),
    ] {
        let output = Command::new("nm")
            .arg("-j")
            .arg("-p")
            .arg(archive)
            .output()
            .expect("run nm; prepare the optimized host catalogues");
        let symbols = String::from_utf8(output.stdout).expect("nm outputs symbol names");
        // SDK readers can refuse bitcode members. An actual optimised object must still
        // supply its C export; reading only compiler builtins does not count as acceptance.
        let entry = if seed {
            "exact_host_create"
        } else {
            "exact_session_create"
        };
        let found = scan(&symbols, entry);
        assert!(
            found.export,
            "nm read no session export in {name}; run the unit's cargo rustc preparation"
        );
        assert!(
            bounded(&found, found.input_rows),
            "catalogue scan exceeds 2N visits, 6N probes, N roots or B copied bytes"
        );
        assert_eq!(!found.roots.is_empty(), seed,
            "{name} compiles optional development decoders: {:?}; keep them in the style reader's link unit", found.roots);
        observations.push((
            name,
            found.input_rows,
            found.rows,
            found.probes,
            found.roots.len(),
        ));
    }
    eprintln!(
        "host catalogue input rows, visits, classifications, refused roots: {observations:?}"
    );
}
fn bounded(scan: &Scan, rows: usize) -> bool {
    scan.rows <= 2 * rows
        && scan.probes <= 6 * rows
        && scan.roots.len() <= rows
        && scan.copied_bytes <= scan.input_bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_refuses_the_original_decoder_and_shared_visitor() {
        for symbol in [
            "__RINvNtCs7WNf9r8rwiz_10serde_json2de10from_sliceNtNtB4_5value5ValueECs4Ze3Fk4zvXB_8contract",
            "__RNvXs_NtCs5lJP1A38sAb_10serde_core2deNtNvXsY_NtB4_5implshNtB4_11Deserialize11deserialize16PrimitiveVisitorNtB4_8Expected3fmtCs4Ze3Fk4zvXB_8contract",
            "__RINvXs2_NtNtCskZ8kEudwi07_10serde_json5value2deNtB8_5ValueNtNtCs85AygffWFx7_10serde_core2de12Deserializer15deserialize_u32NtNvXs14_NtBW_5implsmNtBW_11Deserialize11deserialize16PrimitiveVisitorECsckxMqMSjaC6_8contract",
            "__RNvNtCs0_11exact_style5table14SelectionTable4read",
            "__RINvCs0_11exact_style10read_traceINtCs1_4core5ProbeEE",
        ] {
            let found = scan(symbol, "exact_session_create");
            assert_eq!(
                found.roots.len(),
                1,
                "the unconditional decoder seed must be refused: {symbol}"
            );
        }
        let core = scan(
            "_exact_session_create\n__RNvNtCs0_8contract3map9SourceMap22read_development_table\n",
            "exact_session_create",
        );
        assert!(core.roots.is_empty());
        assert_eq!(core.rows, 4);
        let mach_o = format!("_{PINNED}");
        for formatter in [PINNED, &mach_o] {
            assert!(scan(formatter, "exact_session_create").roots.is_empty());
            let other_formatter = format!("{formatter}.extra");
            assert_eq!(
                scan(&other_formatter, "exact_session_create").roots,
                [other_formatter]
            );
        }
        let doubled = format!("__{PINNED}");
        assert_eq!(scan(&doubled, "exact_session_create").roots, [doubled]);
    }

    /// The formatter as one host's catalogue names it.
    const PINNED: &str = "_RNvXs_NtCs5lJP1A38sAb_10serde_core2deNtNvXs14_NtB4_5implsmNtB4_11Deserialize11deserialize16PrimitiveVisitorNtB4_8Expected3fmtCsbjjmcjw9ZRe_8contract";

    #[test]
    fn the_formatter_is_matched_with_any_crate_disambiguators() {
        let rehashed = PINNED
            .replace("Cs5lJP1A38sAb_", "Cs9xQ2mZ0aLk7_")
            .replace("Csbjjmcjw9ZRe_", "CsA1b2_");
        let empty = PINNED
            .replace("Cs5lJP1A38sAb_", "Cs_")
            .replace("Csbjjmcjw9ZRe_", "Cs_");
        for accepted in [PINNED, &rehashed, &empty] {
            assert!(u32_formatter(accepted), "{accepted}");
            let found = scan(&format!("_{accepted}"), "exact_session_create");
            assert!(found.roots.is_empty(), "{accepted}");
        }
        for refused in [
            format!("{rehashed}.extra"),
            rehashed.replace("5implsm", "5implsh"),
            rehashed.replace("Cs9xQ2mZ0aLk7_", "Cs9x.2mZ0aLk7_"),
            rehashed.replace("CsA1b2_", "CsA1-b2_"),
            "_RINvXs2_NtNtCskZ8kEudwi07_10serde_json5value2deNtB8_5ValueNtNtCs85AygffWFx7_10serde_core2de12Deserializer15deserialize_u32NtNvXs14_NtBW_5implsmNtBW_11Deserialize11deserialize16PrimitiveVisitorECsckxMqMSjaC6_8contract".into(),
        ] {
            assert!(!u32_formatter(&refused), "{refused}");
            assert_eq!(scan(&refused, "exact_session_create").roots, [refused.clone()]);
        }
    }
    #[test]
    fn catalogue_work_is_two_visits_and_at_most_six_probes_per_symbol() {
        for (record, refused, probes) in [
            ("_exact_session_create", false, 4),
            (
                "__RNvNtCs0_11exact_style5table14SelectionTable4read",
                true,
                3,
            ),
            (
                "__RINvCs0_11exact_style10read_traceINtCs1_4core5ProbeEE",
                true,
                4,
            ),
            (PINNED, false, 5),
            (
                "__RNvNtCs0_8contract3map9SourceMap22read_development_table",
                false,
                6,
            ),
        ] {
            for rows in [64, 512, 4096] {
                let symbols = format!("{record}\n").repeat(rows);
                let start = std::time::Instant::now();
                let mut got = scan(&symbols, "exact_session_create");
                assert_eq!((got.rows, got.probes), (2 * rows, probes * rows));
                assert_eq!(got.roots.len(), if refused { rows } else { 0 });
                assert!(bounded(&got, rows));
                eprintln!(
                    "catalogue: {rows} rows, {} visits, {} classifications, {} copied bytes, {} us",
                    got.rows,
                    got.probes,
                    got.copied_bytes,
                    start.elapsed().as_micros()
                );
                let excess = scan(&symbols, "exact_session_create");
                got.rows += excess.rows;
                got.probes += excess.probes;
                got.copied_bytes += excess.copied_bytes;
                assert!(
                    !bounded(&got, rows),
                    "the repeated-scan seed must be refused"
                );
            }
        }
    }
}
