use exact_apple_tool::{
    build::{self, Options},
    ledger::{live_symbols, product_link_map},
    root, Result,
};
use std::fs;

fn byte_product_lock() -> Result<fs::File> {
    let directory = root().join("target/skelios");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .append(true)
        .open(directory.join("byte-build.lock"))
        .map_err(|error| error.to_string())?;
    lock.lock().map_err(|error| error.to_string())?;
    Ok(lock)
}

#[test]
#[ignore = "reads live symbols from device products with each native input selection"]
fn control_readers_link_by_use() -> Result<()> {
    let _product = byte_product_lock()?;
    let options = Options {
        simulator: false,
        development: false,
        reference: false,
    };
    let selected = [
        (
            "control-link-field",
            "    input aria-label=\"Field\"\n",
            [true, false, false, false],
        ),
        (
            "control-link-key",
            "    input keydown=readKey aria-label=\"Key\"\n",
            [true, true, false, false],
        ),
        (
            "control-link-hover",
            "    column hover=readHover width=80 height=44\n",
            [false, false, true, false],
        ),
        (
            "control-link-edit",
            "    input input=readInput aria-label=\"Edit\"\n",
            [true, false, false, true],
        ),
    ];
    let selection =
        |name: &str, product: build::Product, expected: [bool; 4]| -> Result<Vec<String>> {
            let map = product_link_map(&product)?;
            let symbols = live_symbols(&map)?;
            assert!(symbols.len() > 100, "{name}: no native link symbols");
            Ok(audit(name, &symbols, expected))
        };
    let mut failures = Vec::new();
    for (name, view, expected) in selected {
        let source = root().join("target/lane/native-input-links").join(name);
        fs::create_dir_all(&source).map_err(|e| e.to_string())?;
        fs::write(
            source.join("app.json"),
            fs::read_to_string(root().join("apps/hello/app.json"))
                .unwrap()
                .replace("  \"contractEdition\": \"slate-1\",\n", ""),
        )
        .map_err(|e| e.to_string())?;
        let path = source.join("app.contract");
        fs::write(&path, format!(
            "component App\n  state count = 0\n  action readKey(value: string)\n    count = count + 1\n  action readHover(entered: bool)\n    count = count + 1\n  action readInput(value: string)\n    count = count + 1\n  view\n{view}"
        )).map_err(|e| e.to_string())?;
        failures.extend(selection(
            name,
            build::build_app_from(options, name, &path)?,
            expected,
        )?);
    }
    for name in [
        "hello",
        "apple-images",
        "apple-navigation",
        "apple-list",
        "notes",
    ] {
        failures.extend(selection(
            name,
            build::build_app(options, name)?,
            [false, false, false, matches!(name, "apple-list" | "notes")],
        )?);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

fn audit(name: &str, symbols: &[&[u8]], expected: [bool; 4]) -> Vec<String> {
    let names = [
        "_exact_clock_shown_install_field_policy",
        "_exact_clock_shown_install_key_receiver",
        "_exact_clock_shown_install_hover_receiver",
        "_exact_clock_shown_text",
    ];
    let mut failures: Vec<_> = names
        .into_iter()
        .zip(expected)
        .filter(|&(symbol, present)| symbols.contains(&symbol.as_bytes()) != present)
        .map(|(symbol, present)| format!("{name}: {symbol} expected live={present}"))
        .collect();
    if !expected[1] && !expected[2] {
        failures.extend(
            symbols
                .iter()
                .map(|symbol| String::from_utf8_lossy(symbol))
                .filter(|symbol| {
                    symbol.contains("input_slots")
                        && (symbol.contains("dispatch_reader") || symbol.contains("live_reader"))
                })
                .map(|symbol| format!("{name}: unselected native receiver routine {symbol}")),
        );
    }
    failures
}

#[test]
fn a_longer_link_symbol_cannot_supply_a_missing_entry() {
    let symbols = live_symbols(b"# Symbols:\n# Address\tSize    \tFile  Name\n0x1000\t0x10\t[ 1] \xff\n0x1010\t0x10\t[ 1] _exact_clock_shown_text_matches\n# Dead Stripped Symbols:\n<<dead>> 0x10 [ 1] _exact_clock_shown_text\n").unwrap();
    assert!(symbols.contains(&b"_exact_clock_shown_text_matches".as_slice()));
    assert!(!symbols.contains(&b"_exact_clock_shown_text".as_slice()));
}
