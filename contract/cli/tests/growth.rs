//! The compiler's time grows with the plan, not its square: a root holding
//! four times the uses of one component compiles in about four times as long.
//! Each per-use pass that answered a question by scanning or copying every
//! declaration made that longer: such scans once took 8,000 uses to ten
//! seconds, and main measured 17.1x here before they went. Put back one at a
//! time, each of the thirteen takes this test's ratio from 3.9-4.3 to 4.8-16.
// Thread CPU time is read through `libc`, a dependency on unix only.
#![cfg(unix)]
use std::path::Path;
use std::time::Duration;

/// A component's states, actions and buttons, one of each per `j`.
const EACH: usize = 16;
/// Root states per use, each with an initializer that reads another state.
const ROOTS: usize = 4;

/// `uses` uses of a component with a prop and [`EACH`] states, actions and
/// buttons pressing them, each action calling one more whose parameter the
/// calls type, inlined into the root, beside [`ROOTS`] root states a use. The
/// buttons are not the platform's own, so the warning pass reads their faces'
/// rows at every use. Every per-use question the compiler asks (a slot's type
/// after a body or a call, a name in scope, a state or action by name, a
/// button's face) is asked many times a use, so a scan for any of them shows.
fn app(uses: usize) -> String {
    let mut source = String::from("component App\n  state first = 0\n");
    for i in 0..uses * ROOTS {
        source.push_str(&format!("  state s{i} = first\n"));
    }
    source.push_str("  view\n    column\n");
    for i in 0..uses {
        source.push_str(&format!("      Card(label=\"c{i}\")\n"));
    }
    source.push_str("\ncomponent Card\n  props\n    label: string\n");
    for j in 0..EACH {
        source.push_str(&format!("  state n{j} = 0\n"));
    }
    source.push_str("  state total = 0\n  action add(by)\n    total = total + by\n");
    for j in 0..EACH {
        source.push_str(&format!(
            "  action bump{j}\n    n{j} = n{j} + 1\n    add(1)\n"
        ));
    }
    source.push_str("  view\n    column\n      text label\n");
    for j in 0..EACH {
        source.push_str(&format!(
            "      button press=bump{j} appearance=\"none\"\n        text `${{n{j}}}`\n"
        ));
    }
    source
}

/// This thread's CPU time: what a busy machine's other work does not add to.
fn cpu() -> Duration {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `t` is a valid timespec for the call to fill.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) },
        0
    );
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

/// The mapped compilation with its warnings, excluding the CLI's separate
/// advice passes: its CPU time and its plan's bytes.
fn timed(path: &Path) -> (Duration, Vec<u8>) {
    let start = cpu();
    let (compiled, _warnings) = contract::compile_path_all_warned(path, true);
    let took = cpu() - start;
    (took, compiled.unwrap().0.encode())
}

#[test]
fn four_times_the_uses_compile_in_about_four_times_as_long() {
    let uses = 250;
    let dir = std::env::temp_dir().join(format!("contract-growth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (small_app, large_app) = (dir.join("small.contract"), dir.join("large.contract"));
    std::fs::write(&small_app, app(uses)).unwrap();
    std::fs::write(&large_app, app(uses * 4)).unwrap();
    // The least CPU time of three of each, taken in turns.
    let (mut small, mut large) = (Duration::MAX, Duration::MAX);
    let (mut small_bytes, mut large_bytes) = (None, None);
    for _ in 0..3 {
        for (app, best, bytes) in [
            (&small_app, &mut small, &mut small_bytes),
            (&large_app, &mut large, &mut large_bytes),
        ] {
            let (took, plan) = timed(app);
            *best = (*best).min(took);
            assert!(
                bytes.as_ref().is_none_or(|b| *b == plan),
                "the same source compiled to different bytes"
            );
            *bytes = Some(plan);
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    // Linear measures 3.9-4.3 (debug and host-dev); the least of the scans
    // put back, a handler's action found by `position`, measures 4.8-5.2.
    assert!(
        ratio <= 4.6,
        "{uses} uses took {small:?} and {} took {large:?}: {ratio:.1}x for 4x the uses",
        uses * 4
    );
}

// The CLI runs clock advice outside the compilation timed above.
fn clock_advice_growth(declarations: usize, source: impl Fn(usize) -> String) {
    let small_file = contract_syntax::parse(&source(declarations)).unwrap();
    let large_file = contract_syntax::parse(&source(declarations * 4)).unwrap();
    let (mut small, mut large) = (Duration::MAX, Duration::MAX);
    for _ in 0..3 {
        for (file, best) in [(&small_file, &mut small), (&large_file, &mut large)] {
            let start = cpu();
            let warnings = contract_analyze::resource_clock_warnings(file);
            *best = (*best).min(cpu() - start);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
    }
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!(
        "clock advice: {declarations} declarations {small:?}, {} {large:?}: {ratio:.1}x",
        declarations * 4
    );
    // Leave room for ordered-map lookups, but reject quadratic growth.
    assert!(
        ratio <= 6.0,
        "clock advice grew {ratio:.1}x for 4x the declarations"
    );
}

#[test]
fn resource_clock_advice_grows_with_functions() {
    clock_advice_growth(50, |count| {
        let mut source = String::new();
        for i in 0..count {
            source.push_str(&format!("fn f{i}(x: number) -> number = x + {i}\n"));
        }
        source.push_str("component App\n  state s = 0\n  view\n    text `${s}`\n");
        source
    });
}

#[test]
fn resource_clock_advice_grows_with_derives() {
    clock_advice_growth(300, |count| {
        let mut source = String::from("component App\n  state s = 0\n");
        for i in 0..count {
            source.push_str(&format!("  derive d{i} = s + {i}\n"));
        }
        source.push_str("  view\n    text `${s}`\n");
        source
    });
}

#[test]
fn imported_names_grow_with_the_scope() {
    let dir = std::env::temp_dir().join(format!("contract-import-growth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::new();
    for count in [500, 2000] {
        let shapes = (0..count)
            .map(|i| format!("type S{i} = {{ id: string }}\n"))
            .collect::<String>();
        let names = (0..count).map(|i| format!("S{i}")).collect::<Vec<_>>();
        std::fs::write(dir.join(format!("shapes{count}.contract")), shapes).unwrap();
        let path = dir.join(format!("app{count}.contract"));
        std::fs::write(&path, format!(
            "use {} from \"./shapes{count}.contract\"\ncomponent App\n  state s: option<S0> = none\n  view\n    text \"imports\"\n",
            names.join(", ")
        )).unwrap();
        paths.push(path);
    }
    scope_growth(&dir, &paths);
}

fn scope_growth(dir: &Path, paths: &[std::path::PathBuf]) {
    let mut best = [Duration::MAX; 2];
    for _ in 0..3 {
        for (i, path) in paths.iter().enumerate() {
            best[i] = best[i].min(timed(path).0);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
    let ratio = best[1].as_secs_f64() / best[0].as_secs_f64();
    eprintln!("scopes: {best:?}, {ratio:.2}x");
    assert!(
        ratio < 7.0,
        "4x the declarations took {ratio:.2}x the CPU time"
    );
}

#[test]
fn file_scopes_share_the_programs_names() {
    let dir = std::env::temp_dir().join(format!("contract-files-growth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::new();
    for count in [10, 40] {
        let mut source = String::new();
        for i in 0..count {
            source.push_str(&format!("use S{i}_0 from \"./s{i}.contract\"\n"));
            let shapes = (0..50)
                .map(|j| format!("type S{i}_{j} = {{ id: string }}\n"))
                .collect::<String>();
            std::fs::write(dir.join(format!("s{i}.contract")), shapes).unwrap();
        }
        source.push_str(
            "component App\n  state s: option<S0_0> = none\n  view\n    text \"files\"\n",
        );
        let path = dir.join(format!("app{count}.contract"));
        std::fs::write(&path, source).unwrap();
        paths.push(path);
    }
    scope_growth(&dir, &paths);
}

#[test]
fn action_injects_grow_with_the_channels_they_reach() {
    let dir = std::env::temp_dir().join(format!("contract-inject-growth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut paths = Vec::new();
    for count in [200, 800] {
        let mut source = String::from("component Root\n  state n = 0\n");
        for i in 0..count {
            source.push_str(&format!("  action a{i}\n    n = n + {i}\n"));
        }
        source.push_str("  provide\n");
        for i in 0..count {
            source.push_str(&format!("    a{i}\n"));
        }
        source.push_str("  view\n    column\n");
        for i in 0..count / 10 {
            source.push_str(&format!("      Child{i}()\n"));
        }
        for i in 0..count / 10 {
            source.push_str(&format!("component Child{i}\n  inject\n"));
            for j in 0..40 {
                source.push_str(&format!("    a{}: action\n", (i * 7 + j) % count));
            }
            source.push_str(&format!(
                "  view\n    button press=a{}\n      text \"child\"\n",
                i * 7 % count
            ));
        }
        let path = dir.join(format!("app{count}.contract"));
        std::fs::write(&path, source).unwrap();
        paths.push(path);
    }
    scope_growth(&dir, &paths);
}

#[test]
fn parsing_providers_grows_with_the_section() {
    let source = |count| {
        let mut source = String::from("component App\n  state n = 0\n  provide\n");
        for i in 0..count {
            source.push_str(&format!("    p{i} = n\n"));
        }
        source.push_str("  view\n    text \"providers\"\n");
        source
    };
    let sources = [source(1000), source(4000)];
    let mut best = [Duration::MAX; 2];
    for _ in 0..3 {
        for (i, source) in sources.iter().enumerate() {
            let start = cpu();
            let file = contract_syntax::parse(source).unwrap();
            best[i] = best[i].min(cpu() - start);
            assert_eq!(
                file.components[0].provides.len(),
                if i == 0 { 1000 } else { 4000 }
            );
        }
    }
    let ratio = best[1].as_secs_f64() / best[0].as_secs_f64();
    eprintln!("provide parsing: {best:?}, {ratio:.2}x");
    assert!(
        ratio < 7.0,
        "4x the providers took {ratio:.2}x the CPU time"
    );
}

/// Curve B2 (`LLP 1243.000` `1243.000/linear-composed-build`): composed stateful
/// interactive components with computed prop expressions and shared derives at
/// 160 vs 1,280 uses (8× scale). Previously O(U^2 log U) in `sharing.rs`.
fn composed_b2(uses: usize) -> String {
    let mut source = String::from(
        "type Item = {\n  id: number,\n  label: string,\n  price: number,\n}\n\ncomponent App:\n  state base = 10\n  state tax = 2\n  view:\n    column\n",
    );
    for i in 0..uses {
        source.push_str(&format!(
            "      ProductRow(title=\"Item {i}\", amount=base + {i}, extra=tax)\n"
        ));
    }
    source.push_str(
        "\ncomponent ProductRow\n  props\n    title: string\n    amount: number\n    extra: number\n  state qty = 1\n  derive subtotal = (amount + extra) * qty\n  derive badge = subtotal > 50 ? \"bulk\" : \"std\"\n  action inc\n    qty = qty + 1\n  view\n    row\n      text title\n      text `${subtotal}`\n      text badge\n      button press=inc appearance=\"none\"\n        text `${qty}`\n",
    );
    source
}

#[test]
fn composed_stateful_uses_scale_linearly_curve_b2() {
    let dir = std::env::temp_dir().join(format!("contract-b2-growth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let small_path = dir.join("small.contract");
    let large_path = dir.join("large.contract");
    std::fs::write(&small_path, composed_b2(160)).unwrap();
    std::fs::write(&large_path, composed_b2(1280)).unwrap();
    let (mut small, mut large) = (Duration::MAX, Duration::MAX);
    for _ in 0..3 {
        small = small.min(timed(&small_path).0);
        large = large.min(timed(&large_path).0);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    eprintln!("curve B2 (160 -> 1280 uses, 8x): {small:?} -> {large:?}, ratio={ratio:.2}x");
    assert!(
        ratio <= 9.2,
        "8x composed uses took {ratio:.2}x CPU time ({small:?} -> {large:?}), exceeding 9.2x linear ceiling"
    );
}

/// Curve D (`LLP 1243.002` D4 / Wave 4): binary-branch `slot` wrappers nested `depth` levels
/// deep (2^depth virtual leaf sites under full expansion!). With unexpanded closed-interface
/// frontend checking in `contract/types`, depth-16 (65,536 virtual leaves!) compiles in
/// milliseconds and stays strictly O(depth) in both time and `.plan` bytes.
fn curve_d_slot_tree(depth: usize) -> String {
    let mut s =
        String::from("component App\n  view\n    column\n      W0()\n        text \"leaf\"\n\n");
    for level in 0..depth {
        s.push_str(&format!("component W{level}\n  slot\n  view\n    column\n"));
        if level + 1 < depth {
            s.push_str(&format!(
                "      W{}()\n        children\n      W{}()\n        children\n\n",
                level + 1,
                level + 1
            ));
        } else {
            s.push_str("      row\n        children\n      row\n        children\n\n");
        }
    }
    s
}

#[test]
fn unexpanded_closed_interface_checking_defeats_exponential_slot_blowup_curve_d() {
    // Depth 16 = 2^16 = 65,536 virtual leaves under naive syntactic expansion (which would
    // either blow up memory/time or trip expansion limits). With Wave 4 unexpanded frontend
    // checking, both `contract_types::check` and full `contract::compile` stay O(depth).
    let src16 = curve_d_slot_tree(16);
    let file16 = contract_syntax::parse(&src16).unwrap();
    let t0 = cpu();
    let checked = contract_types::check(&file16, contract_lower::tags::style)
        .expect("Curve D depth-16 must typecheck unexpanded");
    let type_time = cpu() - t0;
    assert_eq!(
        checked.expanded.unexpanded.len(),
        16,
        "all 16 closed slot wrappers must stay unexpanded during typecheck: {:?}",
        checked.expanded.unexpanded
    );
    let t1 = cpu();
    let plan = contract::compile(&src16).expect("Curve D depth-16 must compile to Frames plan");
    let compile_time = cpu() - t1;
    let bytes = plan.encode().len();
    eprintln!(
        "Curve D depth-16 (2^16=65536 virtual leaves): typecheck={type_time:?}, full compile={compile_time:?}, plan={bytes} B (defs={}, uses={}, slots={})",
        plan.component_defs.len(),
        plan.component_uses.len(),
        plan.component_slots.len()
    );
    assert_eq!(plan.component_defs.len(), 16);
    assert!(
        plan.uses_frames_format(),
        "Curve D depth-16 must populate Format-7 FRAMES_MASK"
    );
    assert!(
        bytes < 10 * 1024,
        "Curve D depth-16 plan must stay < 10 KB (linear in depth, not 2^16), got {bytes} B"
    );
    assert!(
        compile_time < Duration::from_secs(2),
        "Curve D depth-16 compile must stay well under 2s, took {compile_time:?}"
    );

    // W1 negative/soundness checks on unexpanded closed components:
    // 1. A bad prop type at a use site is still caught and reported.
    let bad_prop = "component App:\n  view:\n    column:\n      W0(n=\"oops\"):\n        text \"x\"\ncomponent W0(n: number):\n  slot\n  view:\n    column:\n      row:\n        children\n      row:\n        children\n";
    let err = contract::compile(bad_prop).expect_err("mistyped prop on unexpanded use must refuse");
    assert_eq!(err.id, "type-prop", "{err}");

    // 2. A read-after-write inside an unexpanded closed component's local action is still refused.
    let mut bad_raw = String::from("component App:\n  view:\n    column:\n");
    for i in 0..16 {
        bad_raw.push_str(&format!("      BadCard(id=\"c{i}\")\n"));
    }
    bad_raw.push_str(
        "component BadCard(id: string):\n  state x = 0\n  action bump:\n    x = 1\n    x = x + 1\n  view:\n    button(\"go\", press=bump, appearance=\"none\", testId=id):\n      text `${x}`\n",
    );
    let err = contract::compile(&bad_raw)
        .expect_err("read-after-write inside unexpanded closed component must still refuse");
    assert_eq!(err.id, "analyze-read-after-assign", "{err}");

    // 3. A bad `provide` inside a slot fill of an unexpanded closed wrapper is still refused.
    let bad_provide = "component App:\n  provide:\n    tok = 42\n  view:\n    column:\n      W0():\n        Need()\ncomponent W0:\n  slot\n  view:\n    column:\n      row:\n        children\n      row:\n        children\ncomponent Need:\n  inject:\n    tok: string\n  view:\n    text tok\n";
    let err = contract::compile(bad_provide)
        .expect_err("bad provide reaching an inject inside an unexpanded slot fill must refuse");
    assert_eq!(err.id, "type-provide", "{err}");

    // 4. Verify a massive 4,000-use stateful closed-interface app stays linear & fast.
    let src_big = composed_b2(4000);
    let file_big = contract_syntax::parse(&src_big).unwrap();
    let t_big = cpu();
    let checked_big = contract_types::check(&file_big, contract_lower::tags::style)
        .expect("4,000-use composed app must typecheck unexpanded");
    let big_type_time = cpu() - t_big;
    assert!(
        checked_big.expanded.unexpanded.contains("ProductRow"),
        "ProductRow must stay unexpanded during frontend check on 4,000-use app"
    );
    let t_big_compile = cpu();
    let plan_big = contract::compile(&src_big).expect("4,000-use composed app compiles");
    let big_compile_time = cpu() - t_big_compile;
    eprintln!(
        "Curve B2 4,000 uses (unexpanded frontend): typecheck={big_type_time:?}, full compile={big_compile_time:?}, plan={} B (defs={}, uses={})",
        plan_big.encode().len(),
        plan_big.component_defs.len(),
        plan_big.component_uses.len()
    );
    assert_eq!(plan_big.component_defs.len(), 1);
    assert_eq!(plan_big.component_uses.len(), 4000);
    assert!(
        big_type_time < Duration::from_secs(2),
        "4,000-use unexpanded typecheck took {big_type_time:?}"
    );

    // 5. Routed apps also benefit from unexpanded closed-interface checking across screens,
    //    while lowering still safely falls back to expansion on `ComponentTier::Defs` (when
    //    `selective` rejects framed components that stayed unexpanded in the frontend).
    let mut routed = String::from(
        "routes nav {\n  home \"/\" Home\n  other \"/other\" Other\n}\n\ncomponent App\n  view\n    column\n      outlet\n\ncomponent Home\n  view\n    column\n",
    );
    for i in 0..10 {
        routed.push_str(&format!("      Tile(title=\"h{i}\")\n"));
    }
    routed.push_str("\ncomponent Other\n  view\n    column\n");
    for i in 0..10 {
        routed.push_str(&format!("      Tile(title=\"o{i}\")\n"));
    }
    routed.push_str(
        "\ncomponent Tile\n  props\n    title: string\n  state clicks = 0\n  action bump\n    clicks = clicks + 1\n  view\n    button \"tap\" press=bump appearance=\"none\"\n      text `${title}:${clicks}`\n",
    );
    let routed_file = contract_syntax::parse(&routed).unwrap();
    let routed_checked = contract_types::check(&routed_file, contract_lower::tags::style)
        .expect("routed app with repeated closed component must typecheck");
    assert!(
        routed_checked.expanded.unexpanded.contains("Tile"),
        "closed component used across route screens must stay unexpanded during typecheck"
    );
    let routed_frames = contract::compile(&routed).expect("routed app compiles to Frames");
    assert_eq!(routed_frames.component_defs.len(), 1);
    assert_eq!(routed_frames.component_uses.len(), 20);
    // Lowering the same routed app at `ComponentTier::Defs` (where stateful `Tile` is not
    // admitted as a Slice-A def) must fall back to full expansion instead of failing with
    // `lower-uninlined-use`.
    let routed_defs = contract::compile_at_tier(&routed, contract::ComponentTier::Defs)
        .expect("Defs tier must safely re-expand unexpanded closed components it disqualifies");
    assert!(routed_defs.component_defs.is_empty());
}
