//! W1 checks for `LLP 1228.001` D4.1 (`WebOverlay` immutability over `&Plan`).

use super::{admission, grouped, plan_overlay, resource, viewport_pointer};
use exact_kernel::PropId;
use exact_plan::Rows;
use serde_json::json;
use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
};

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read web/src directory") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.contains("test") {
                out.push(path);
            }
        }
    }
}

fn production_plan_mutation_hits(source: &str) -> Vec<(usize, String)> {
    let mut hits = Vec::new();
    let mut in_cfg_test = false;
    let mut brace_depth: usize = 0;
    let mut test_brace_floor: Option<usize> = None;

    for (idx, raw) in source.lines().enumerate() {
        let trimmed = raw.trim();
        let code = match trimmed.find("//") {
            Some(pos) => trimmed[..pos].trim(),
            None => trimmed,
        };
        if code.starts_with("#[cfg(test)]") {
            in_cfg_test = true;
            test_brace_floor = None;
        }
        let opens = code.chars().filter(|&c| c == '{').count();
        let closes = code.chars().filter(|&c| c == '}').count();
        if in_cfg_test {
            if test_brace_floor.is_none() && opens > 0 {
                test_brace_floor = Some(brace_depth);
            }
            brace_depth = brace_depth.saturating_add(opens).saturating_sub(closes);
            if let Some(floor) = test_brace_floor {
                if brace_depth <= floor {
                    in_cfg_test = false;
                    test_brace_floor = None;
                }
            } else if code.ends_with(';') {
                in_cfg_test = false;
            }
            continue;
        }
        brace_depth = brace_depth.saturating_add(opens).saturating_sub(closes);

        let bad_mut_exact_plan = code.contains("&mut exact_plan::Plan");
        let bad_mut_plan = code.contains("&mut Plan")
            && !code.contains("&mut PlanBuilder")
            && !code.contains("&mut plan::Plan");
        let bad_to_mut = code.contains(".to_mut()");
        if bad_mut_exact_plan || bad_mut_plan || bad_to_mut {
            hits.push((idx + 1, trimmed.to_owned()));
        }
    }
    hits
}

#[test]
fn no_production_web_pass_mutates_plan_or_calls_to_mut() {
    // Seeded-mutation self-check (W1): verify the scanner refuses both `&mut exact_plan::Plan`
    // and `.to_mut()` mutations while permitting `&mut PlanBuilder` and `#[cfg(test)]` blocks.
    let seeded_mut_plan = "fn bad(p: &mut exact_plan::Plan) { let _ = p; }";
    assert_eq!(
        production_plan_mutation_hits(seeded_mut_plan).len(),
        1,
        "seeded &mut exact_plan::Plan must be refused"
    );
    let seeded_to_mut = "fn bad(p: &mut exact_plan::Plan) { p.bindings.to_mut().clear(); }";
    assert_eq!(
        production_plan_mutation_hits(seeded_to_mut).len(),
        1,
        "seeded .to_mut() must be refused"
    );
    let allowed = "fn ok(b: &mut PlanBuilder) { let _ = b; }\n#[cfg(test)]\nmod t { fn x(p: &mut exact_plan::Plan) { p.bindings.to_mut(); } }";
    assert!(
        production_plan_mutation_hits(allowed).is_empty(),
        "PlanBuilder and #[cfg(test)] blocks must be allowed"
    );

    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    files.sort();
    assert!(!files.is_empty(), "expected production files under web/src");

    let mut violations = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("read web source");
        for (line, snippet) in production_plan_mutation_hits(&text) {
            violations.push(format!("{}:{}: {}", file.display(), line, snippet));
        }
    }
    assert!(
        violations.is_empty(),
        "production web passes must not mutate exact_plan::Plan or call .to_mut():\n{}",
        violations.join("\n")
    );
}

#[test]
fn hello_plan_takes_zero_clone_borrowed_overlay_fast_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root");
    let hello = root.join("apps/hello/app.contract");
    let (compiled, map) = contract::compile_path_mapped(&hello).expect("compile apps/hello");
    let before = compiled.encode();
    let (admitted, _) = map.admitted_manifest().expect("hello manifest");

    let stage_a = plan_overlay::lower_stage_a(&compiled, &admitted.json).expect("stage a");
    assert!(
        matches!(stage_a, Cow::Borrowed(_)),
        "apps/hello stage A must stay zero-clone Borrowed"
    );

    let mut census = crate::census::Census::default();
    let (_grouped, stage_c) = plan_overlay::lower_stage_bc(&stage_a, false, &mut census);
    assert!(
        matches!(stage_c, Cow::Borrowed(_)),
        "apps/hello stage B+C must stay zero-clone Borrowed"
    );
    assert_eq!(
        compiled.encode(),
        before,
        "input Plan must remain byte-identical after web overlay passes"
    );
}

#[test]
fn overlay_deltas_do_not_mutate_input_and_seeded_omission_changes_output() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Overlay test","app":{"id":"dev.exact.fixture.overlay","name":"Overlay test"},"hatches":{"pane-adapter":["ios"]}}"#,
    )
    .unwrap();
    let entry = app.join("app.contract");
    fs::write(
        &entry,
        r#"shape Window
  width: number
component App
  resource viewport = exactViewport() as shape Window
  view
    section hatch="pane-adapter" title="native"
      text "hello"
"#,
    )
    .unwrap();
    let (mut plan, _) = contract::compile_path_mapped(&entry).expect("compile test plan");
    // Re-tag the `title` binding as `NativeViewProps` in the test fixture so
    // `omit_native_hatch_props` exercises its binding-override overlay delta too.
    let mut bindings: Vec<_> = plan.bindings.iter().collect();
    let title = bindings
        .iter()
        .position(|b| b.id == PropId::Title as u16)
        .expect("title binding");
    bindings[title].id = PropId::NativeViewProps as u16;
    plan.bindings = Rows::from(bindings);
    let before = plan.encode();

    // 1. omit_native_hatch_props emits a non-empty delta without mutating `plan`.
    let mut overlay = plan_overlay::WebOverlay::default();
    admission::omit_native_hatch_props(&plan, &mut overlay);
    assert!(
        !overlay.is_empty(),
        "native hatch binding must record a WebOverlay delta"
    );
    let after_hatch = overlay.effective(&plan);
    assert!(
        matches!(after_hatch, Cow::Owned(_)),
        "non-empty overlay must materialize an owned effective Plan"
    );
    assert_ne!(
        after_hatch.encode(),
        before,
        "seeded omission check: skipping omit_native_hatch_props changes the materialized Plan"
    );
    assert_eq!(
        plan.encode(),
        before,
        "input Plan must remain byte-identical after omit_native_hatch_props"
    );

    // 2. omit_unread_viewport strips unread viewport resource without mutating `after_hatch`.
    let before_vp = after_hatch.encode();
    let vp_overlay = resource::sources::omit_unread_viewport(&after_hatch);
    assert!(
        !vp_overlay.is_empty(),
        "unread viewport resource must record a WebOverlay delta"
    );
    let after_vp = vp_overlay.effective(&after_hatch);
    assert_ne!(
        after_vp.encode(),
        before_vp,
        "seeded omission check: skipping omit_unread_viewport changes the materialized Plan"
    );
    assert_eq!(
        after_hatch.encode(),
        before_vp,
        "stage input Plan must remain byte-identical after omit_unread_viewport"
    );

    // 3. auth::lower + grouped::neutral + viewport_pointer::lower leave their input immutable.
    let mut auth_overlay = plan_overlay::WebOverlay::default();
    admission::auth::lower(&plan, &mut auth_overlay, &json!({}));
    grouped::neutral(&plan, &mut auth_overlay);
    let (_sheet, vp_ptr_overlay) = viewport_pointer::lower(&plan);
    let _ = vp_ptr_overlay.effective(&plan);
    assert_eq!(plan.encode(), before);
}
