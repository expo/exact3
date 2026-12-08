use super::*;
use std::collections::BTreeMap;

// Read the ledger's live-symbol rows, retaining only their names and sizes.
fn modules(map: &[u8]) -> BTreeMap<String, u64> {
    let text = String::from_utf8_lossy(map);
    let mut live = false;
    let mut seen = false;
    let mut bytes = BTreeMap::new();
    for line in text.lines() {
        if line.starts_with("# ") {
            if line.ends_with(':') {
                live = line == "# Symbols:";
            }
            continue;
        }
        if !live {
            continue;
        }
        let fields: Vec<_> = line.splitn(3, '\t').collect();
        if fields.len() != 3 {
            continue;
        }
        let size = u64::from_str_radix(fields[1].trim().trim_start_matches("0x"), 16)
            .expect("link-map symbol size");
        let (_, symbol) = fields[2].split_once(']').expect("link-map symbol object");
        seen = true;
        let symbol = symbol.trim();
        if matches!(symbol, "_exact_links_requests" | "_exact_links_transport") {
            *bytes.entry(symbol.to_string()).or_default() += size;
        }
        if exact_apple_tool::ledger::rust_crate(symbol) != Some("exact_runner") {
            continue;
        }
        let tail = symbol
            .split_once("12exact_runner")
            .expect("runner crate path")
            .1;
        if tail.starts_with("9transport") && tail.contains("9Transport3new") {
            *bytes.entry("Transport::new".into()).or_default() += size;
        }
        for (name, encoded) in [
            ("request", "7request"),
            ("transport", "9transport"),
            ("runner::fetches", "6runner7fetches"),
            ("runner::request_links", "6runner13request_links"),
            ("runner::transport", "6runner9transport"),
            ("fetch_template", "14fetch_template"),
        ] {
            if tail.starts_with(encoded) {
                *bytes.entry(name.to_string()).or_default() += size;
            }
        }
    }
    assert!(
        seen,
        "link map has no live symbols; rebuild the device product"
    );
    bytes
}

fn no_requests(bytes: &BTreeMap<String, u64>) -> std::result::Result<(), String> {
    let reached: Vec<_> = bytes
        .iter()
        .filter(|(name, _)| {
            matches!(
                name.as_str(),
                "request"
                    | "transport"
                    | "fetch_template"
                    | "_exact_links_requests"
                    | "_exact_links_transport"
            )
        })
        .collect();
    if reached.is_empty() {
        Ok(())
    } else {
        Err(format!("hello retains request/transport symbols: {reached:?}; select their link entries only for plans that declare them"))
    }
}

#[test]
#[ignore = "prepare the device catalogues with exact-apple-tool prebuild device"]
fn hello_device_links_no_request_or_transport() -> Result<()> {
    let options = || Options {
        reference: false,
        simulator: false,
        development: false,
    };
    let hello = build::build_app_from(
        options(),
        "hello-request-control",
        &root().join("apps/hello/app.contract"),
    )?;
    let map = |p: &build::Product| {
        std::fs::read(p.bundle.parent().unwrap().join("link.map")).map_err(|e| e.to_string())
    };
    let inventory = modules(&map(&hello)?);
    let count = |module| inventory.get(module).copied().unwrap_or(0);
    for module in [
        "request",
        "transport",
        "runner::fetches",
        "runner::request_links",
        "runner::transport",
        "fetch_template",
        "Transport::new",
        "_exact_links_requests",
        "_exact_links_transport",
    ] {
        eprintln!("hello {module}: {} named live bytes", count(module));
    }

    let out = root().join("target/request-ratchet/request-seed");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    std::fs::write(out.join("app.json"), std::fs::read_to_string(root().join("apps/hello/app.json")).unwrap().replace("  \"contractEdition\": \"slate-1\",\n", ""))
        .map_err(|e| e.to_string())?;
    let source = out.join("app.contract");
    std::fs::write(
        &source,
        "shape Reply\n  value: string\n\nsource declared() as shape Reply\n  url \"https://example.test/value\"\n\ncomponent Hello\n  resource value = declared() as shape Reply else empty()\n  view\n    text \"Hello world\"\n",
    )
    .map_err(|e| e.to_string())?;
    let request = build::build_app_from(options(), "hello-request-seed", &source)?;
    let request_symbols = modules(&map(&request)?);
    for selected_only in ["fetch_template", "_exact_links_requests"] {
        assert!(
            request_symbols.get(selected_only).copied().unwrap_or(0) > 0,
            "request control is missing {selected_only}"
        );
    }
    for implementation in ["runner::fetches", "runner::request_links"] {
        assert!(
            request_symbols.get(implementation).copied().unwrap_or(0) > count(implementation),
            "request control reaches no further into {implementation}"
        );
    }
    let refusal = no_requests(&request_symbols)
        .expect_err("declaring a request must retain the request part");
    assert!(refusal.contains("_exact_links_requests"), "{refusal}");
    eprintln!("declared-request root linked into Hello and refused: {refusal}");

    std::fs::write(
        &source,
        "component Hello\n  state playing = false\n  action start\n    playing = true\n  sequence tune when playing\n    play([], bpm=120)\n  view\n    button \"Play\" press=start\n",
    )
    .map_err(|e| e.to_string())?;
    let sequence = build::build_app_from(options(), "hello-sequence-control", &source)?;
    let sequence_symbols = modules(&map(&sequence)?);
    let refusal = no_requests(&sequence_symbols)
        .expect_err("declaring a sequence must retain the transport part");
    assert!(refusal.contains("\"transport\""), "{refusal}");
    assert!(
        sequence_symbols
            .get("_exact_links_transport")
            .copied()
            .unwrap_or(0)
            > 0
    );
    eprintln!(
        "declared sequence control: executable {} bytes; {sequence_symbols:?}",
        sequence.executable_bytes
    );

    // The independent direct-call mutation is retained in request-reach.patch.
    no_requests(&inventory).map_err(Into::into)
}

#[test]
fn request_and_transport_statics_are_refused_by_name_and_size() {
    let empty_runner = b"# Symbols:\n0x0\t0x1\t[0] _main\n# Dead Stripped Symbols:\n";
    assert_eq!(no_requests(&modules(empty_runner)), Ok(()));
    for module in ["7request", "9transport"] {
        let map = format!("# Symbols:\n# Address\tSize\tFile Name\n0x0\t0x1\t[0] __RNvNtCs0_12exact_runner6runner4boot\n0x1\t0x1\t[0] __RNvNtCs0_12exact_runner{module}11TEST_STATIC\n# Dead Stripped Symbols:\n");
        let error = no_requests(&modules(map.as_bytes())).unwrap_err();
        assert!(error.contains(&format!("{:?}, 1", &module[1..])), "{error}");
    }
    let root = b"# Symbols:\n0x0\t0x0\t[0] _exact_links_requests\n";
    let error = no_requests(&modules(root)).unwrap_err();
    assert!(error.contains("_exact_links_requests"), "{error}");
}

#[test]
fn nested_runner_protocol_symbols_are_counted() {
    let mut map = String::from("# Symbols:\n");
    for (path, bytes) in [("7fetches", 1), ("13request_links", 2), ("9transport", 3)] {
        map.push_str(&format!(
            "0x0\t0x{bytes:x}\t[0] __RNvNtNtCs0_12exact_runner6runner{path}11TEST_STATIC\n"
        ));
    }
    map.push_str("# Dead Stripped Symbols:\n");
    let measured = modules(map.as_bytes());
    assert_eq!(
        measured,
        [
            ("runner::fetches".into(), 1),
            ("runner::request_links".into(), 2),
            ("runner::transport".into(), 3),
        ]
        .into()
    );
}
