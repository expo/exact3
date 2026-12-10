//! Hostless ABI parity, source-contract, plist, and single-archive selector tests (`LLP 1252` D5, W1).

use exact_macos::{
    build::{emit_links, preview_recipe_args, select_for_plan},
    plist::render_info_plist,
    MacosAppConfig, WindowConfig,
};
use std::{collections::BTreeMap, fs, path::Path};

fn parse_swift_enum(swift: &str, enum_name: &str) -> BTreeMap<String, u32> {
    let marker = format!("enum {enum_name}: UInt32 {{");
    let (_, after) = swift
        .split_once(&marker)
        .unwrap_or_else(|| panic!("missing {marker} in generated Scene.swift"));
    let (body, _) = after
        .split_once('}')
        .unwrap_or_else(|| panic!("unterminated {marker}"));
    let mut map = BTreeMap::new();
    for line in body.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("case ") else {
            continue;
        };
        let Some((name, val)) = rest.split_once('=') else {
            continue;
        };
        let clean = name.trim().trim_matches('`').to_ascii_lowercase();
        let id: u32 = val.trim().parse().expect("valid enum discriminant");
        map.insert(clean, id);
    }
    map
}

fn check_scene_abi(swift: &str) -> Result<usize, String> {
    let swift_tables = parse_swift_enum(swift, "SceneTable");
    let swift_arrays = parse_swift_enum(swift, "SceneArray");
    if swift_tables.is_empty() || swift_arrays.is_empty() {
        return Err("empty SceneTable or SceneArray enum".into());
    }
    let mut matched = 0;
    for (&ref name, &swift_id) in &swift_tables {
        let Some(rust_table) = exact_scene::Table::named(name) else {
            return Err(format!("Swift SceneTable.{name} missing in Rust Table"));
        };
        let rust_id = rust_table as u32;
        if rust_id != swift_id {
            return Err(format!(
                "SceneTable.{name} mismatch: Swift={swift_id} vs Rust={rust_id}"
            ));
        }
        matched += 1;
    }
    for (name, &swift_id) in &swift_arrays {
        // Swift strips underscores in enum case names (e.g. `glyph_lines` -> `glyphlines`).
        let mut found = None;
        for wire in 0u32..128 {
            if let Some(arr) = exact_scene::Array::of(wire) {
                if arr.name().replace('_', "").eq_ignore_ascii_case(name) {
                    found = Some(wire);
                    break;
                }
            }
        }
        let Some(rust_id) = found else {
            return Err(format!("Swift SceneArray.{name} missing in Rust Array"));
        };
        if rust_id != swift_id {
            return Err(format!(
                "SceneArray.{name} mismatch: Swift={swift_id} vs Rust={rust_id}"
            ));
        }
        matched += 1;
    }
    Ok(matched)
}

#[test]
fn scene_swift_table_and_array_ids_match_rust_and_compile_under_appkit_with_w1_seed() {
    // Verify base, typography, and native catalogues (every non-extension table must match Rust).
    let base_count = check_scene_abi(exact_scene::SWIFT).unwrap();
    assert!(base_count > 10);
    assert!(
        exact_scene::SWIFT.contains("#elseif canImport(AppKit)\nimport AppKit"),
        "Scene.swift must import AppKit on macOS"
    );
    assert!(
        exact_scene::TYPOGRAPHY_SWIFT
            .contains("#if canImport(UIKit) || canImport(AppKit)\nfunc textDecoration("),
        "textDecoration must be available under AppKit"
    );
    assert!(
        exact_scene::TYPOGRAPHY_SWIFT
            .contains("#if canImport(UIKit) || canImport(AppKit)\nfunc textAlignment("),
        "textAlignment must be available under AppKit"
    );

    // Verify GlyphLines sits strictly before sparse extensions in Tier-2 headers (`LLP 1252` D2.1).
    let (_, tier2_swift) = exact_scene::TIER2_HEADERS[0];
    let tier2_tables = parse_swift_enum(tier2_swift, "SceneTable");
    assert!(
        tier2_tables.contains_key("glyphlines"),
        "Tier-2 Scene.swift must declare SceneTable.glyphlines"
    );
    let max_non_sparse = *tier2_tables.values().max().unwrap();
    assert_eq!(
        tier2_tables["glyphlines"], max_non_sparse,
        "GlyphLines must sit at the end of non-sparse tables before sparse extensions"
    );

    // W1 seeded mutation: shifting a SceneTable discriminant by +1 must be refused.
    let seeded = exact_scene::SWIFT.replacen("case `paint` = ", "case `paint` = 99", 1);
    assert_ne!(seeded, exact_scene::SWIFT);
    let err = check_scene_abi(&seeded).unwrap_err();
    assert!(err.contains("SceneTable.paint mismatch"), "{err}");
}

#[test]
fn seeded_macos_swift_source_contract_enforces_perf_and_ownership_laws() {
    let swift_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("swift");
    let mut files: Vec<_> = fs::read_dir(&swift_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "swift"))
        .collect();
    files.sort();
    assert!(files.len() >= 7, "expected at least 7 Swift host files");

    fn audit(sources: &[(String, String)]) -> Result<usize, String> {
        let mut tracking_sites = 0usize;
        for (name, text) in sources {
            let lines = text.lines().count();
            if lines > 1500 {
                return Err(format!("{name} has {lines} lines (cap 1500)"));
            }
            let code_lines: String = text
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            if code_lines.contains("static var") {
                return Err(format!("{name} contains process-wide `static var` (P12)"));
            }
            if code_lines.contains("func resetCursorRects(") {
                return Err(format!(
                    "{name} overrides resetCursorRects (forbidden by LLP 1252 D3.2)"
                ));
            }
            let hits = code_lines.matches("NSTrackingArea(").count();
            if hits > 0 && name != "SessionView.swift" {
                return Err(format!(
                    "{name} constructs NSTrackingArea outside SessionView.swift (D3.2)"
                ));
            }
            tracking_sites += hits;
            if code_lines.contains("func keyDown(")
                && code_lines.contains("rebuildKeyViewLoopIfNeeded(")
            {
                return Err(format!(
                    "{name} rebuilds key-view loop eagerly inside keyDown (D3.1)"
                ));
            }
        }
        if tracking_sites != 1 {
            return Err(format!(
                "expected exactly 1 NSTrackingArea construction site, found {tracking_sites}"
            ));
        }
        Ok(tracking_sites)
    }

    let sources: Vec<(String, String)> = files
        .iter()
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(p).unwrap(),
            )
        })
        .collect();
    assert_eq!(audit(&sources).unwrap(), 1);

    // W1 seed 1: adding a per-node `resetCursorRects` override must fail.
    let mut seeded_cursor = sources.clone();
    seeded_cursor[0]
        .1
        .push_str("\noverride func resetCursorRects() {}\n");
    assert!(audit(&seeded_cursor)
        .unwrap_err()
        .contains("resetCursorRects"));

    // W1 seed 2: adding a second NSTrackingArea inside Controls.swift must fail.
    let mut seeded_tracking = sources.clone();
    let controls = seeded_tracking
        .iter_mut()
        .find(|(n, _)| n == "Controls.swift")
        .unwrap();
    controls
        .1
        .push_str("\nlet _ = NSTrackingArea(rect: .zero, options: [], owner: nil)\n");
    assert!(audit(&seeded_tracking)
        .unwrap_err()
        .contains("NSTrackingArea"));

    // W1 seed 3: calling rebuildKeyViewLoopIfNeeded inside keyDown must fail.
    let mut seeded_tab = sources.clone();
    let controls = seeded_tab
        .iter_mut()
        .find(|(n, _)| n == "Controls.swift")
        .unwrap();
    controls
        .1
        .push_str("\nfunc _seedKeyDown() { rebuildKeyViewLoopIfNeeded() }\n");
    assert!(audit(&seeded_tab).unwrap_err().contains("keyDown"));

    // W1 seed 4: adding `static var` global state must fail (`P12`).
    let mut seeded_global = sources;
    seeded_global[0].1.push_str("\nstatic var leaked = 0\n");
    assert!(audit(&seeded_global).unwrap_err().contains("static var"));
}

#[test]
fn swift_sources_pass_swift_format_on_macos() {
    #[cfg(not(target_os = "macos"))]
    return;
    #[cfg(target_os = "macos")]
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let format = |text: &str| -> String {
            let mut child = Command::new("xcrun")
                .args(["swift-format", "format"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("xcrun swift-format");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for dir in ["swift", "bench"] {
            for entry in fs::read_dir(root.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|e| e != "swift") {
                    continue;
                }
                let src = fs::read_to_string(&path).unwrap();
                assert_eq!(
                    format(&src),
                    src,
                    "run `xcrun swift-format format -i {}`",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn seeded_manifest_and_plist_validation_refuses_bad_bounds_and_escapes_xml() {
    let mut cfg = MacosAppConfig::parse_json(
        r#"{"name": "Alder & Spindle", "id": "com.example.shop", "host": {"macos": {"minimumOS": "14.2", "window": {"width": 800, "height": 600, "minWidth": 320, "minHeight": 240}}}}"#,
        "shop",
    )
    .unwrap();
    let xml = render_info_plist(&cfg).unwrap();
    assert!(xml.contains("Alder &amp; Spindle"));
    assert!(xml.contains("<string>14.2</string>"));
    assert!(xml.contains("NSAutoFillRequiresTextContentTypeForOneTimeCodeOnMac"));
    assert!(xml.contains("<real>800</real>"));

    // Missing host.macos falls back cleanly to defaults.
    let minimal = MacosAppConfig::parse_json(r#"{"name": "Shop"}"#, "shop").unwrap();
    assert_eq!(minimal.minimum_os, "14.0");
    assert_eq!(minimal.window.width, 900.0);

    // W1 seed: minWidth > width must fail loudly (`P13`).
    cfg.window = WindowConfig {
        width: 300.0,
        height: 400.0,
        min_width: 500.0,
        min_height: 200.0,
    };
    assert!(render_info_plist(&cfg)
        .unwrap_err()
        .contains("cannot exceed"));
}

#[test]
fn single_archive_recipe_selector_matches_plan_capabilities_and_no_std_hello() {
    let hello = contract::compile("component App:\n  view:\n    text \"Hello world\"\n").unwrap();
    let cfg = MacosAppConfig::defaults_for("hello");
    let (sel_rel, args_rel) = preview_recipe_args(&hello, &cfg, true).unwrap();
    assert_eq!(sel_rel.archive_plan.piece, "session");
    assert!(
        sel_rel.no_std,
        "release hello must select exact_core_no_std"
    );
    assert!(!sel_rel.styled_measure);
    assert!(
        args_rel.iter().any(|a| a.contains("exact_core_no_std")),
        "{args_rel:?}"
    );
    assert!(
        args_rel
            .iter()
            .any(|a| a.contains("exact_no_scene_colours")),
        "macOS Core products must pass exact_no_scene_colours: {args_rel:?}"
    );
    let (_, links_hello) = emit_links(&sel_rel);
    assert!(links_hello.contains("exact_session_create("));
    assert!(!links_hello.contains("exact_session_create_styled("));

    // Interactive plan with scroll selects strictly ONE archive (`inputs`) and captured ABI.
    let interactive = contract::compile(
        "component App:\n  state n = 0\n  action bump:\n    n = n + 1\n  view:\n    scroll height=200 width=300:\n      button \"Tap\" press=bump\n      text `${n}`\n",
    )
    .unwrap();
    let sel_int = select_for_plan(&interactive, &cfg, true);
    assert_eq!(sel_int.archive_plan.piece, "inputs");
    assert!(!sel_int.no_std);
    assert!(sel_int.styled_measure);
    let (hdr, links_int) = emit_links(&sel_int);
    assert!(hdr.contains("exact_clock_shown_scroll_quiet"));
    assert!(links_int.contains("let exact_session_press = exact_clock_shown_press"));

    // Tier-2 plan auto-promotes `tier2`, keeps Tier-1 (`apps/hello`) free of `MacGlyphTextView`.
    assert!(!links_hello.contains("MacGlyphTextView(frame:"));
    let tier2 = contract::compile(
        "component App:\n  view:\n    text \"Balanced headline\" text-wrap=\"balance\"\n",
    )
    .unwrap();
    let sel_t2 = select_for_plan(&tier2, &cfg, true);
    assert!(sel_t2.tier2, "text-wrap=balance must auto-promote Tier-2");
    assert!(sel_t2.archive_plan.tier2);
    let (hdr_t2, links_t2) = emit_links(&sel_t2);
    assert!(hdr_t2.contains("exact_session_font_ref"));
    assert!(links_t2.contains("MacGlyphTextView(frame: .zero)"));

    // Field plan selects `Field.swift` helpers while hello emits zero `SceneTextField` symbols.
    assert!(!links_hello.contains("SceneTextField("));
    let field_plan = contract::compile(
        "component App:\n  state s = \"\"\n  action edit(v: string):\n    s = v\n  view:\n    input value=s input=edit placeholder=\"Search\" aria-label=\"Search\"\n",
    )
    .unwrap();
    let sel_f = select_for_plan(&field_plan, &cfg, true);
    assert!(sel_f.field);
    let (_, links_f) = emit_links(&sel_f);
    assert!(links_f.contains("SceneTextField(nodeId:"));
}
