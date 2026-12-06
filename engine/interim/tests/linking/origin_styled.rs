//! Notebook over its origin collection measured by a styled platform, constructed through
//! `Collecting::from_styled_selected` over Notebook's registry selection, against an unstyled
//! host over the same registry. Notebook's registry selects a list without seek and no
//! request, so the styled product links neither the seek driver, nor request settlement, nor
//! the reply-input observer the requests entry carries; the seed, given a constant full link
//! set, links all three and is refused.
use super::super::kept::added_symbols;
use super::super::{
    cargo_at, demangled_symbols, scratch_parent, stripped_bytes, symbol_output, tools,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Each audited entry an optimized product can inline, by the name its DWARF records give it.
const INLINABLE: [&str; 4] = [
    "append_request",
    "land_aborts",
    "collect_aborts",
    "take_aborted_answer",
];

/// What only a selection of seek or of requests links: the seek driver's entry and request
/// settlement.
const UNSELECTED: &[&str] = &[
    "::drive_seek",
    "::append_request",
    "::land_aborts",
    "::collect_aborts",
    "::take_aborted_answer",
    "::fulfill_reported",
];

/// The reply-input observer only the requests entry links: its trace and the statuses it
/// keeps and compares, by the names their DWARF records give them.
const OBSERVER: [&str; 3] = [
    "trace_projection_reads",
    "capture_reply_status",
    "compare_reply_status",
];

/// The observer's module: a symbol naming it is its code, unless it only drops one of its
/// types, as every origin product's state does for its empty fields.
const OBSERVER_MODULE: &str = "exact_runner::runner::origin::projection::";

/// The lines of `demangled` that are code of the observer's module.
fn observer_code(demangled: &str) -> Vec<&str> {
    let code = |line: &&str| {
        let name = line.splitn(3, ' ').nth(2).unwrap_or("");
        !name.starts_with("core::ptr::drop_in_place")
            && !name.starts_with("core::ptr::drop_glue")
            && !name.ends_with(" as core::ops::drop::Drop>::drop")
            && name.contains(OBSERVER_MODULE)
    };
    demangled.lines().filter(code).collect()
}

/// The VM's read-logging instances, which only a demand object's table names, as their
/// symbols name them: the interpreter and its host over a logging read record, the
/// evaluation entries and the table.
const LOGGED: [&str; 4] = [
    "exact_runner::vm::Run<core::cell::RefCell<",
    "exact_runner::vm::eval_logged::<core::cell::RefCell<",
    "exact_runner::vm::LOGGED",
    "exact_runner::vm::marked::run_logged",
];

/// The same instances as DWARF names an inlined body: an interpreter entry over a logging
/// read record (`machine::run`'s included), and the marked entry.
const LOGGED_INLINED: [&str; 2] = [
    "^(eval_logged|run|step|run_marked)<.*core::cell::RefCell<",
    "^run_logged$",
];

/// The lines of `demangled` that are a read-logging instance.
fn logged_code(demangled: &str) -> Vec<&str> {
    let named = |line: &&str| LOGGED.iter().any(|name| line.contains(name));
    demangled.lines().filter(named).collect()
}

#[test]
fn the_logging_check_names_the_logging_interpreter_and_not_the_plain_one() {
    let run = "1000 t exact_runner::machine::run::<exact_plan::value::Value, exact_runner::vm::Run<core::cell::RefCell<alloc::vec::Vec<(exact_plan::generated::Opcode, u64)>>>>";
    let host = "1001 t <exact_runner::vm::Run<core::cell::RefCell<alloc::vec::Vec<(exact_plan::generated::Opcode, u64)>>> as exact_runner::machine::Host<exact_plan::value::Value>>::load_derive";
    let entry = "1002 t exact_runner::vm::eval_logged::<core::cell::RefCell<alloc::vec::Vec<(exact_plan::generated::Opcode, u64)>>>";
    let table = "1003 r exact_runner::vm::LOGGED";
    let plain =
        "1004 t exact_runner::machine::run::<exact_plan::value::Value, exact_runner::vm::Run<()>>";
    let unit = "1005 t exact_runner::vm::eval_logged::<()>";
    let symbols = [run, host, entry, table, plain, unit].join("\n");
    assert_eq!(logged_code(&symbols), [run, host, entry, table]);
}

/// What of the reply-input observer `binary` links, its symbols `demangled`: code of its
/// types, each named entry as code or as an inlined body, and the read-logging interpreter
/// its trace evaluates with.
fn observer(binary: &Path, demangled: &str) -> Vec<String> {
    let named = |line: &&str| OBSERVER.iter().any(|name| line.contains(name));
    let mut linked: Vec<String> = observer_code(demangled)
        .into_iter()
        .map(str::to_owned)
        .collect();
    linked.extend(demangled.lines().filter(named).map(str::to_owned));
    linked.extend(inlined(binary, &OBSERVER));
    linked.extend(logged_code(demangled).into_iter().map(str::to_owned));
    let logged = LOGGED_INLINED.iter().filter(|p| inlined_as(binary, p));
    linked.extend(logged.map(|pattern| format!("inlined {pattern}")));
    linked
}

#[test]
fn the_observer_check_counts_code_and_not_drop_glue() {
    let body = "1000 t <exact_runner::runner::origin::projection::ProjectionReads>::body";
    let kept = "1001 t <hashbrown::raw::RawTable<((exact_runner::runner::source::Target, exact_plan::generated::Opcode), exact_runner::runner::origin::projection::KeptStatus)>>::reserve_rehash";
    let glue =
        "1002 t core::ptr::drop_glue::<exact_runner::runner::origin::projection::ReplyStatus>";
    let drop = "1003 t <hashbrown::raw::RawTable<((exact_runner::runner::source::Target, exact_plan::generated::Opcode), exact_runner::runner::origin::projection::KeptStatus)> as core::ops::drop::Drop>::drop";
    let other =
        "1004 t <exact_runner::runner::Runner<_>>::observe_projection::<exact_runner::vm::Outcome>";
    let symbols = [body, kept, glue, drop, other].join("\n");
    assert_eq!(observer_code(&symbols), [body, kept]);
}

/// The lines of `demangled` that name an entry Notebook's registry does not select.
fn unselected(demangled: &str) -> Vec<&str> {
    let named = |line: &&str| UNSELECTED.iter().any(|name| line.contains(name));
    demangled.lines().filter(named).collect()
}

#[test]
fn the_unselected_check_names_the_seek_driver_and_request_settlement() {
    let seek =
        "1000 t <exact_runner::runner::Runner<exact_engine_origin::OriginSource>>::drive_seek";
    let request = "1001 t <exact_runner::runner::Runner<_>>::append_request";
    let list = "1002 t <exact_runner::runner::Runner<_>>::apply_list_feedback";
    let abort = "1003 t <exact_engine_interim::Interim<_>>::land_aborts";
    let land = "1004 t <exact_runner::runner::Runner<_>>::fulfill_reported";
    let collect = "1005 t <exact_runner::runner::Runner<_>>::collect_aborts";
    let take = "1006 t <exact_runner::runner::Runner<_>>::take_aborted_answer";
    let symbols = [seek, request, list, abort, land, collect, take].join("\n");
    assert_eq!(
        unselected(&symbols),
        [seek, request, abort, land, collect, take]
    );
    assert_eq!(unselected(list), Vec::<&str>::new());
}

/// The release products retain line tables, the runner's too, so an inlined body is visible;
/// on macOS they are packed into each product's dSYM.
fn notebook_products(products: &[&str]) -> (PathBuf, BTreeMap<String, PathBuf>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut build = cargo_at(&root, &scratch_parent(&root), false);
    build.args([
        "build",
        "--locked",
        "-p",
        "exact-engine-origin",
        "--release",
        "--config",
        "profile.release.lto=\"fat\"",
        "--config",
        "profile.release.opt-level=\"z\"",
        "--config",
        "profile.release.strip=false",
    ]);
    for package in ["exact-kernel", "exact-runner", "taffy"] {
        build.args([
            "--config",
            &format!("profile.release.package.{package}.opt-level=3"),
        ]);
    }
    for package in ["exact-engine-origin", "exact-runner"] {
        build.args([
            "--config",
            &format!("profile.release.package.{package}.debug=\"line-tables-only\""),
        ]);
    }
    if cfg!(target_os = "macos") {
        build.args(["--config", "profile.release.split-debuginfo=\"packed\""]);
    }
    let binaries = tools::artifacts(build.args(products.iter().flat_map(|p| ["--example", p])));
    (root, binaries)
}

/// The names of `names` that `binary`'s DWARF records as an inlined body.
fn inlined(binary: &Path, names: &[&str]) -> Vec<String> {
    names
        .iter()
        .filter_map(|name| {
            let name = name.trim_start_matches("::");
            let pattern = format!("^{}(<|$)", regex_escaped(name));
            inlined_as(binary, &pattern).then(|| format!("inlined ::{name}"))
        })
        .collect()
}

/// Whether `binary`'s DWARF records an inlined body whose name matches `pattern`.
fn inlined_as(binary: &Path, pattern: &str) -> bool {
    let debug = if cfg!(target_os = "macos") {
        binary.with_extension("dSYM")
    } else {
        binary.to_path_buf()
    };
    let mut dwarf = if cfg!(target_os = "macos") {
        let mut command = Command::new("xcrun");
        command.arg("dwarfdump");
        command
    } else {
        Command::new("llvm-dwarfdump")
    };
    let name = format!("--name={pattern}");
    let entries = symbol_output(dwarf.args(["--debug-info", "--regex", &name]).arg(&debug));
    entries
        .lines()
        .any(|line| line.ends_with("DW_TAG_inlined_subroutine"))
}

/// `name` with each character a regular expression gives a meaning escaped.
fn regex_escaped(name: &str) -> String {
    name.chars().fold(String::new(), |mut out, c| {
        if "\\.^$|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

#[test]
fn the_dwarf_pattern_escapes_generic_arguments_only_where_needed() {
    assert_eq!(regex_escaped("land_aborts"), "land_aborts");
    assert_eq!(
        regex_escaped("eval_logged<core::cell::RefCell"),
        "eval_logged<core::cell::RefCell"
    );
    assert_eq!(regex_escaped("a.b(c)"), "a\\.b\\(c\\)");
}

/// Each product opens Notebook's list, adds a note, opens it and prints the title it opened
/// with; all three print the same. The styled product links neither unselected entry and
/// prints its stripped size beside the unstyled one's, with the symbols it adds.
#[test]
#[ignore = "builds Notebook over its origin collection, styled and unstyled, optimized"]
fn notebook_over_the_styled_origin_engine_links_no_unselected_entry() {
    let products = [
        "notebook-origin-host",
        "notebook-origin-styled-host",
        "notebook-origin-styled-seed",
    ];
    let (root, binaries) = notebook_products(&products);
    let output = tempfile::tempdir().unwrap();
    let out = output.path();
    let notebook = root.join("apple/tool/tests/origin/default-order/app.contract");
    let app = contract::compile_path_collection_mapped(&notebook).unwrap();
    let envelope = out.join("notebook.envelope");
    std::fs::write(&envelope, &app.envelope).unwrap();
    let shown = products.map(|name| {
        let run = Command::new(&binaries[name]).arg(&envelope).output();
        let run = run.unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{name}: {stderr}");
        String::from_utf8(run.stdout).unwrap()
    });
    assert!(shown[0].contains("\"a\""), "the opened note: {}", shown[0]);
    assert_eq!(shown, [0, 0, 0].map(|_| shown[0].clone()));
    let [unstyled, styled, seed] = products.map(|name| {
        let bytes = stripped_bytes(&binaries[name], &out.join(format!("{name}.stripped")));
        (bytes, demangled_symbols(&binaries[name]))
    });
    let added = added_symbols(&unstyled.1, &styled.1);
    let seeded = added_symbols(&styled.1, &seed.1);
    println!(
        "Notebook origin stripped: unstyled {} B, styled selected {} B ({:+}), seed {} B ({:+} over styled); the styled adds {} symbols, the seed {}:\n{}",
        unstyled.0,
        styled.0,
        styled.0 as i64 - unstyled.0 as i64,
        seed.0,
        seed.0 as i64 - styled.0 as i64,
        added.len(),
        seeded.len(),
        added.join("\n"),
    );
    assert_eq!(unselected(&unstyled.1), Vec::<&str>::new());
    assert_eq!(unselected(&styled.1), Vec::<&str>::new());
    let [unstyled_inline, styled_inline, seed_inline] =
        products.map(|name| inlined(&binaries[name], &INLINABLE));
    assert!(unstyled_inline.is_empty(), "{unstyled_inline:?}");
    assert!(styled_inline.is_empty(), "{styled_inline:?}");
    let mut refused = unselected(&seed.1);
    refused.extend(seed_inline.iter().map(String::as_str));
    for required in UNSELECTED {
        assert!(
            refused.iter().any(|line| line.contains(required)),
            "the seed must link {required}"
        );
    }
    println!("the seed is refused by:\n{}", refused.join("\n"));
    for (name, symbols) in [
        ("notebook-origin-host", &unstyled.1),
        ("notebook-origin-styled-host", &styled.1),
    ] {
        let linked = observer(&binaries[name], symbols);
        assert!(linked.is_empty(), "{name} links {linked:#?}");
    }
    let seeded = observer(&binaries["notebook-origin-styled-seed"], &seed.1);
    for required in OBSERVER.iter().chain(&["RefCell<"]) {
        assert!(
            seeded.iter().any(|line| line.contains(required)),
            "the seed must link {required}: {seeded:#?}"
        );
    }
    println!("the seed's observer:\n{}", seeded.join("\n"));
}

/// The runner's router, which only a selected router row links: code its module defines,
/// not the drop glue of its types that every product holds.
const ROUTER: &str = "exact_runner::runner::router::";

/// How many symbols of `demangled` are code the router module defines.
fn routed(demangled: &str) -> usize {
    let name = |line: &str| line.splitn(3, ' ').nth(2).unwrap_or("").to_owned();
    let defined = |line: &&str| name(line).trim_start_matches('<').starts_with(ROUTER);
    demangled.lines().filter(defined).count()
}

#[test]
fn the_router_check_counts_router_code_and_not_drop_glue_of_its_types() {
    let code = "1000 t exact_runner::runner::router::routing";
    let method = "1001 t <exact_runner::runner::router::RouterContext as Routing>::commit";
    let glue = "1002 t core::ptr::drop_glue::<Option<exact_runner::runner::router::RouterChange>>";
    assert_eq!(routed(&format!("{code}\n{method}\n{glue}")), 2);
    assert_eq!(routed(glue), 0);
}

/// Notebook with its notes in state: the origin Notebook's view and actions over a list.
const MEMORY: &str = r#"shape Note
  id: string
  title: string

component Notebook
  state notes: Note[] = []
  state next = 1
  state draft = ""
  state opened = ""
  state title = ""
  action typeDraft(v: string)
    draft = v
  action add
    notes = notes.concat([Note(id=`${next}`, title=draft)])
    next = next + 1
  action open(n: Note)
    opened = n.id
    title = n.title
  action typeTitle(v: string)
    title = v
  action save
    notes = notes.map(n => n.id == opened ? Note(id=n.id, title=title) : n)
  action done
    opened = ""
  view
    column gap=8
      if opened == ""
        input value=draft input=typeDraft aria-label="New note" testId="draft"
        button "Add note" press=add testId="add"
      if opened != ""
        input value=title input=typeTitle aria-label="Title" testId="title"
        button "Save" press=save testId="save"
        button "Done" press=done testId="done"
      list virtualized=true height=384 estimated-item-height=48 testId="notes"
        for n in notes key=n.id
          row height=48 testId=`row-${n.id}`
            button press=open(n) appearance="none" testId=`open-${n.title}`
              text n.title
"#;

/// Notebook over its origin collection and Notebook with its notes in state, each over a
/// registry filled at run time with the same rows (a list without seek) and each linking the
/// session surface, drive alike; the origin session links no router, and neither selects a
/// request nor links the reply-input observer. The seed, whose registry selects the router
/// row, links the router and is refused.
#[test]
#[ignore = "builds Notebook in memory and over its origin collection, optimized"]
fn the_origin_notebook_session_links_no_router_its_registry_does_not_select() {
    let products = [
        "notebook-memory-styled-host",
        "notebook-origin-session",
        "notebook-origin-session-seed",
    ];
    let (root, binaries) = notebook_products(&products);
    let output = tempfile::tempdir().unwrap();
    let out = output.path();
    let notebook = root.join("apple/tool/tests/origin/default-order/app.contract");
    let app = contract::compile_path_collection_mapped(&notebook).unwrap();
    let envelope = out.join("notebook.envelope");
    std::fs::write(&envelope, &app.envelope).unwrap();
    std::fs::create_dir(out.join("memory")).unwrap();
    let source = out.join("memory/app.contract");
    std::fs::write(&source, MEMORY).unwrap();
    let plan = out.join("memory.plan");
    std::fs::write(&plan, contract::compile_path(&source).unwrap().encode()).unwrap();
    let shown = products.map(|name| {
        let input = if name.contains("memory") {
            &plan
        } else {
            &envelope
        };
        let run = Command::new(&binaries[name]).arg(input).output().unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{name}: {stderr}");
        String::from_utf8(run.stdout).unwrap()
    });
    assert!(shown[0].contains("\"a\""), "the opened note: {}", shown[0]);
    assert_eq!(shown, [0, 0, 0].map(|_| shown[0].clone()));
    let [memory, origin, seed] = products.map(|name| {
        let bytes = stripped_bytes(&binaries[name], &out.join(format!("{name}.stripped")));
        (bytes, demangled_symbols(&binaries[name]))
    });
    println!(
        "Notebook session stripped: in memory {} B, origin {} B ({:+}), seed {} B ({:+})",
        memory.0,
        origin.0,
        origin.0 as i64 - memory.0 as i64,
        seed.0,
        seed.0 as i64 - origin.0 as i64,
    );
    assert_eq!(
        routed(&memory.1),
        0,
        "the in-memory session links the router"
    );
    assert_eq!(routed(&origin.1), 0, "the origin session links the router");
    assert!(routed(&seed.1) > 0, "the seed links no router");
    println!("the seed is refused by {} router symbols", routed(&seed.1));
    for (name, symbols) in [
        ("notebook-memory-styled-host", &memory.1),
        ("notebook-origin-session", &origin.1),
    ] {
        let linked = observer(&binaries[name], symbols);
        assert!(linked.is_empty(), "{name} links {linked:#?}");
    }
}

/// The code only a delivered request's reply runs: the interim's landing and the runner's
/// fulfilment, append and tool step it calls, each as the type that defines it and its name.
const FULFILMENT: &[(&str, &str)] = &[
    ("exact_engine_interim::Interim", "land_reply"),
    ("exact_runner::runner::Runner", "fulfill_reported"),
    ("exact_runner::runner::Runner", "fulfill_now"),
    ("exact_runner::runner::Runner", "fulfill_inner"),
    ("exact_runner::runner::Runner", "append_request"),
    ("exact_runner::runner::Runner", "tool_step"),
];

/// The members of [`FULFILMENT`] that `demangled` defines as code, whatever the type's generic
/// arguments and with or without a local symbol's LLVM suffix; drop glue of their types and
/// closures are not members.
fn fulfilment(demangled: &str) -> Vec<(&'static str, &'static str)> {
    let code = |line| {
        let mut parts = str::splitn(line, 3, ' ');
        let kind = parts.nth(1).unwrap_or("");
        let name = parts.next().unwrap_or("");
        matches!(kind, "t" | "T" | "W").then_some(name)
    };
    let names: Vec<(&str, &str)> = demangled
        .lines()
        .filter_map(code)
        .filter_map(method)
        .collect();
    let defined = |member: &&(&str, &str)| names.contains(member);
    FULFILMENT.iter().filter(defined).copied().collect()
}

/// `<Type<Arguments>>::name`, with an optional ` (.llvm.N)` suffix, as `(Type, name)`; any
/// other symbol (a closure, a trait's method, drop glue) as nothing.
fn method(symbol: &str) -> Option<(&str, &str)> {
    let local = symbol.rsplit_once(" (.llvm.").filter(|(_, suffix)| {
        let digits = suffix.strip_suffix(')').unwrap_or("x");
        !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
    });
    let symbol = local.map_or(symbol, |(name, _)| name);
    let (path, name) = symbol.strip_prefix('<')?.rsplit_once(">::")?;
    let plain = |text: &str| text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let ty = path.split_once('<').map_or(path, |(ty, _)| ty);
    let arguments = &path[ty.len()..];
    let generic = arguments.is_empty() || arguments.starts_with('<') && arguments.ends_with('>');
    (plain(name) && generic && !path.contains(" as ")).then_some((ty, name))
}

#[test]
fn the_fulfilment_check_counts_code_and_not_drop_glue_or_closures() {
    let code = "1000 t <exact_runner::runner::Runner<exact_engine_interim::Declared>>::fulfill_now";
    let land = "1001 t <exact_engine_interim::Interim>::land_reply";
    let glue = "1002 t core::ptr::drop_glue::<exact_runner::runner::Runner<exact_engine_interim::Declared>>::fulfill_now";
    let closure = "1003 t <exact_engine_interim::Interim>::land_reply::{closure#0}";
    let data = "1004 r <exact_engine_interim::Interim>::land_reply";
    let symbols = [code, land, glue, closure, data].join("\n");
    assert_eq!(fulfilment(&symbols), [FULFILMENT[0], FULFILMENT[2]]);
    assert!(fulfilment(&[glue, closure, data].join("\n")).is_empty());
    // A local symbol's LLVM suffix and a spelled-out generic argument name the same code.
    let suffixed = "1005 t <exact_engine_interim::Interim>::land_reply (.llvm.124)";
    let spelled =
        "1006 t <exact_engine_interim::Interim<exact_engine_interim::Declared>>::land_reply";
    for line in [suffixed, spelled] {
        assert_eq!(fulfilment(line), [FULFILMENT[0]], "{line}");
    }
    let other = "1007 t <exact_engine_interim::Interim>::deliver::{closure#0} (.llvm.124)";
    let glue =
        "1008 t core::ptr::drop_in_place::<exact_engine_interim::Interim>::land_reply (.llvm.9)";
    let shim = "1009 t <exact_runner::runner::Runner<D> as core::ops::Fn>::fulfill_now";
    assert!(fulfilment(&[other, glue, shim].join("\n")).is_empty());
}

/// Hello's session and Notebook with its notes in state, each over a run-time registry that
/// selects no reply entry and each linking the session surface (whose `deliver` is the door
/// a device host calls), link none of the fulfilment, nor the reply-input observer and the
/// read-logging interpreter it evaluates with; Hello's also lends a live clock, as a device
/// session exports one. The seed, Hello over a registry that selects the requests row and its
/// reply entry, links every member and the read-logging interpreter, and is refused.
#[test]
#[ignore = "builds Hello's and Notebook's sessions, optimized"]
fn a_session_whose_registry_selects_no_reply_entry_links_no_fulfilment() {
    let products = [
        "hello-session-host",
        "notebook-memory-styled-host",
        "hello-session-reply-seed",
    ];
    let (root, binaries) = notebook_products(&products);
    let output = tempfile::tempdir().unwrap();
    let out = output.path();
    let hello = root.join("apps/hello/app.contract");
    let hello_plan = out.join("hello.plan");
    std::fs::write(
        &hello_plan,
        contract::compile_path(&hello).unwrap().encode(),
    )
    .unwrap();
    std::fs::create_dir(out.join("memory")).unwrap();
    let source = out.join("memory/app.contract");
    std::fs::write(&source, MEMORY).unwrap();
    let memory_plan = out.join("memory.plan");
    let memory = contract::compile_path(&source).unwrap().encode();
    std::fs::write(&memory_plan, memory).unwrap();
    let [hello, memory, seed] = products.map(|name| {
        let plan = if name.contains("notebook") {
            &memory_plan
        } else {
            &hello_plan
        };
        let run = Command::new(&binaries[name]).arg(plan).output().unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{name}: {stderr}");
        let bytes = stripped_bytes(&binaries[name], &out.join(format!("{name}.stripped")));
        (bytes, demangled_symbols(&binaries[name]))
    });
    println!(
        "stripped: Hello's session {} B, Notebook's {} B, the seed {} B ({:+} over Hello's)",
        hello.0,
        memory.0,
        seed.0,
        seed.0 as i64 - hello.0 as i64,
    );
    assert_eq!(fulfilment(&hello.1), [], "Hello's session");
    assert_eq!(fulfilment(&memory.1), [], "Notebook's session");
    assert_eq!(
        fulfilment(&seed.1),
        FULFILMENT,
        "the seed links each member"
    );
    for (name, symbols) in [
        ("hello-session-host", &hello.1),
        ("notebook-memory-styled-host", &memory.1),
    ] {
        let linked = observer(&binaries[name], symbols);
        assert!(linked.is_empty(), "{name} links {linked:#?}");
    }
    let seeded = observer(&binaries["hello-session-reply-seed"], &seed.1);
    let logging = seeded.iter().filter(|line| line.contains("RefCell<"));
    assert!(
        logging.count() > 0,
        "the seed links no logging: {seeded:#?}"
    );
    let members = FULFILMENT
        .iter()
        .map(|(ty, name)| format!("<{ty}>::{name}"));
    println!(
        "the seed is refused by:\n{}",
        members.collect::<Vec<_>>().join("\n")
    );
}
