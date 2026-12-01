//! A product whose plan has no data module links none of the data module's
//! host (LLP 1189 §5.12): the core and reply products' text does not grow
//! over main's, and neither links a symbol of the host or of the engine's
//! interface.
use super::*;

/// What a product without a data module must not link.
const HOST: &[&str] = &["exact_runner_js_host", "exact_js_vm_api"];

fn linked_host(symbols: &str) -> Vec<&str> {
    (symbols.lines())
        .filter(|line| HOST.iter().any(|name| line.contains(name)))
        .collect()
}

/// Whether `product`'s text, in bytes, has not grown over `main`'s.
fn not_grown(main: u64, product: u64) -> bool {
    product <= main
}

#[test]
fn the_module_host_row_refuses_growth_and_a_host_symbol() {
    assert!(not_grown(1000, 1000) && not_grown(1000, 999));
    assert!(!not_grown(1000, 1001));
    let host = "1000 t <exact_runner_js_host::ModuleHost as exact_js_vm_api::Host>::post";
    assert_eq!(linked_host(host), [host]);
    assert!(linked_host("1000 t <exact_runner::runner::Runner<D>>::take_requests").is_empty());
}

#[test]
#[ignore = "links optimized core and reply products here and at main"]
fn module_host_links_only_with_a_data_module() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let products = ["core-host", "reply-host"];
    let build = |source: &Path, target: &Path| {
        let mut build = cargo_at(source, target, false);
        request_settlement::size_build(&mut build);
        for name in products {
            build.args(["--example", name]);
        }
        tools::artifacts(&mut build)
    };
    let here = build(&root, &scratch_parent(&root));
    let control = archive_main(&root, "main");
    let main = build(control.path(), &control.path().join("target"));
    let mut failures = Vec::new();
    for name in products {
        let (before, after) = (text_bytes(&main[name]), text_bytes(&here[name]));
        let delta = after as i64 - before as i64;
        println!("{name}: {before} B .text main, {after} B current, {delta:+} B");
        if !not_grown(before, after) {
            failures.push(format!("{name} .text grew by {delta} B over main"));
        }
        let linked = linked_host(&demangled_symbols(&here[name])).join("\n");
        if !linked.is_empty() {
            failures.push(format!("{name} links the module host: {linked}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
