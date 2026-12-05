//! End-to-end verification for web compiled-once `component_defs`/`component_uses`/
//! `component_slot_fills`, bounded literal specialization (`<= 512 B`), and sibling
//! closure hoisting (`>= 4,096 B`, body-span ratio `<= 2.25x`)
//! (LLP 1210.002 D1 item 3, LLP 1191/compiled-once-components, LLP 1191/sibling-closure-hoisting).

use crate::chunk_api::{
    check_chunk_ratchets, measure_chunk_spans, ChunkRatchetError, HOIST_THRESHOLD_BYTES,
    MAX_BODY_SPAN_RATIO_PERCENT, MAX_SPECIALIZED_BODY_BYTES,
};
use crate::{build, build_with_cold_entries, Build, ColdEntries};
use std::path::Path;

fn write_app(dir: &Path, name: &str, contract_src: &str) {
    std::fs::write(
        dir.join("app.json"),
        serde_json::json!({
            "name": name,
            "app": { "id": format!("test.{}", name.to_ascii_lowercase()), "name": name }
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("app.contract"), contract_src).unwrap();
}

/// Extract the body of the main executable inline `<script>` tag from a published HTML document.
fn extract_inline_script(html: &str) -> String {
    let mut cursor = html;
    let mut best = String::new();
    while let Some(start) = cursor.find("<script>") {
        let rest = &cursor[start + "<script>".len()..];
        let end = rest.find("</script>").expect("closed script tag");
        let body = &rest[..end];
        if body.len() > best.len() {
            best = body.to_owned();
        }
        cursor = &rest[end + "</script>".len()..];
    }
    best
}

/// 7-variant stateful + interactive component fixture with `n` call sites.
fn badge_fixture(n: usize) -> String {
    const VARIANTS: [&str; 7] = [
        "primary",
        "secondary",
        "success",
        "warning",
        "danger",
        "info",
        "muted",
    ];
    let mut s = String::from("component App\n  view\n    column\n");
    for i in 0..n {
        let variant = VARIANTS[i % VARIANTS.len()];
        s.push_str(&format!(
            "      Badge(label=\"Item {i}\", variant=\"{variant}\")\n"
        ));
    }
    s.push_str(
        "\ncomponent Badge\n\
         \x20\x20props\n\
         \x20\x20\x20\x20label: string\n\
         \x20\x20\x20\x20variant: string\n\
         \x20\x20state selected = false\n\
         \x20\x20derive tone = (\n\
         \x20\x20\x20\x20variant == \"primary\" ? \"P\" :\n\
         \x20\x20\x20\x20variant == \"secondary\" ? \"S\" :\n\
         \x20\x20\x20\x20variant == \"success\" ? \"OK\" :\n\
         \x20\x20\x20\x20variant == \"warning\" ? \"W\" :\n\
         \x20\x20\x20\x20variant == \"danger\" ? \"D\" :\n\
         \x20\x20\x20\x20variant == \"info\" ? \"I\" : \"M\")\n\
         \x20\x20derive summary = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`\n\
         \x20\x20action toggle\n\
         \x20\x20\x20\x20selected = !selected\n\
         \x20\x20view\n\
         \x20\x20\x20\x20column\n\
         \x20\x20\x20\x20\x20\x20text summary testId=\"label\"\n\
         \x20\x20\x20\x20\x20\x20button \"Toggle\" press=toggle testId=\"toggle\" width=96\n",
    );
    s
}

#[test]
fn compiled_once_eight_x_seven_variant_stateful_interactive_component() {
    let dir_10 = tempfile::tempdir().unwrap();
    let dir_80 = tempfile::tempdir().unwrap();
    let out_10 = dir_10.path().join("out");
    let out_80 = dir_80.path().join("out");
    write_app(dir_10.path(), "Badge10", &badge_fixture(10));
    write_app(dir_80.path(), "Badge80", &badge_fixture(80));

    let env_10 = build(&Build {
        app: dir_10.path().to_path_buf(),
        out: out_10.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env_10.exit_code, 0,
        "10-use Badge web build refused: {:?}",
        env_10.findings
    );

    let env_80 = build(&Build {
        app: dir_80.path().to_path_buf(),
        out: out_80.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env_80.exit_code, 0,
        "80-use Badge web build refused: {:?}",
        env_80.findings
    );

    let html_10 = std::fs::read_to_string(out_10.join("index.html")).unwrap();
    let html_80 = std::fs::read_to_string(out_80.join("index.html")).unwrap();
    let js_10 = extract_inline_script(&html_10);
    let js_80 = extract_inline_script(&html_80);

    // 1. Compiled-once invariant: exactly 1 helper function `$cmp0`, never duplicated.
    assert_eq!(
        js_10.matches("function $cmp0(").count(),
        1,
        "js_10:\n{js_10}"
    );
    assert_eq!(
        js_80.matches("function $cmp0(").count(),
        1,
        "js_80:\n{js_80}"
    );
    // 80 compact call sites emitted.
    assert_eq!(js_80.matches("...$cmp0(").count(), 80);
    assert!(js_80.contains("...$cmp0('u0'+k,"));
    assert!(js_80.contains("...$cmp0('u79'+k,"));

    // 2. W10 scaling law: <= 96 raw JS bytes per added use across the 8x jump (10 -> 80).
    let delta = js_80.len().saturating_sub(js_10.len());
    let per_use = delta as f64 / 70.0;
    assert!(
        per_use <= 96.0,
        "8x component scaling exceeded 96 B/use: {per_use:.2} B/use (js_10={}, js_80={})",
        js_10.len(),
        js_80.len()
    );

    // 3. Structural body-span ratchet via real oxc_parser AST spans:
    //    zero nested closures >= 4,096 B and body-span ratio <= 2.25x (225%).
    let spans = measure_chunk_spans(&js_80).expect("emitted 80-use JS parses cleanly");
    let ratio_pct = check_chunk_ratchets(js_80.len(), &spans).expect(
        "80-use compiled-once JS must satisfy <= 2.25x body-span and < 4096 B closure ratchets",
    );
    assert!(
        ratio_pct <= MAX_BODY_SPAN_RATIO_PERCENT,
        "body-span ratio {ratio_pct}% exceeded {MAX_BODY_SPAN_RATIO_PERCENT}%"
    );
}

#[test]
fn seeded_inlined_component_blows_past_scaling_and_ratio_ratchets() {
    // W1 seeded fault: simulate naive per-use inlining of the 7-variant stateful component
    // inside `view = () => [...]` (duplicating the 7-branch tone ternary + press closure 80x).
    let mut inlined_rows = String::new();
    for i in 0..80 {
        inlined_rows.push_str(&format!(
            "{{tag:'div',key:'n0:u{i}',attrs:{{}},children:[{{tag:'span',key:'n1:u{i}',attrs:{{'data-testid':'label'}},text:(()=>{{const v='primary';const t=(v==='primary'?'P':v==='secondary'?'S':v==='success'?'OK':v==='warning'?'W':v==='danger'?'D':v==='info'?'I':'M');return 'Item {i} ['+t+':'+(s[{i}]?'on':'off')+']';}})()}},{{tag:'button',key:'n2:u{i}',attrs:{{'data-testid':'toggle'}},text:'Toggle',press:e=>{{e.stopPropagation();turn(()=>{{s[{i}]=!s[{i}];}});}}}}]}},"
        ));
    }
    let seeded_inlined = format!(
        "(()=>{{const s=Array(80).fill(false);const view=()=>[{inlined_rows}];return view;}})();"
    );
    let spans = measure_chunk_spans(&seeded_inlined).expect("seeded JS parses");
    let err = check_chunk_ratchets(seeded_inlined.len(), &spans)
        .expect_err("W1 seeded inline expansion must be refused by check_chunk_ratchets");
    assert!(
        matches!(
            err,
            ChunkRatchetError::UnHoistedNestedClosure { .. }
                | ChunkRatchetError::BodySpanRatioExceeded { .. }
        ),
        "unexpected error: {err:?}"
    );
    // And inlined per-use bytes far exceed the 96 B/use W10 scaling law.
    assert!(
        seeded_inlined.len() / 80 > 300,
        "seeded inlined size per use should blow past 96 B/use (got {})",
        seeded_inlined.len() / 80
    );
}

#[test]
fn cold_sibling_regions_hoist_shared_component_helpers_into_shared_chunk() {
    // Multi-route app with cold request regions >= 4,096 B sharing the 7-variant Badge component.
    const VARIANTS: [&str; 7] = [
        "primary",
        "secondary",
        "success",
        "warning",
        "danger",
        "info",
        "muted",
    ];
    let mut src = String::from(
        "routes nav\n\
         \x20\x20home \"/\" render=request\n\
         \x20\x20alpha \"/alpha\" render=request\n\
         \x20\x20beta \"/beta\" render=request\n\n\
         component App\n\
         \x20\x20action go(url: string)\n\
         \x20\x20\x20\x20nav = push(nav, url)\n\
         \x20\x20view\n\
         \x20\x20\x20\x20column navigationKey=top(nav).name navigate=go\n\
         \x20\x20\x20\x20\x20\x20row\n\
         \x20\x20\x20\x20\x20\x20\x20\x20link href=\"/\"\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20text \"Home\"\n\
         \x20\x20\x20\x20\x20\x20\x20\x20link href=\"/alpha\"\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20text \"Alpha\"\n\
         \x20\x20\x20\x20\x20\x20\x20\x20link href=\"/beta\"\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20text \"Beta\"\n",
    );
    for (route_name, count) in [("home", 120usize), ("alpha", 120usize), ("beta", 120usize)] {
        src.push_str(&format!(
            "      if top(nav).name == \"{route_name}\"\n        column\n"
        ));
        for i in 0..count {
            let v = VARIANTS[i % VARIANTS.len()];
            src.push_str(&format!(
                "          Badge(label=\"{route_name} item number {i}\", variant=\"{v}\")\n"
            ));
        }
    }
    src.push_str(
        "\ncomponent Badge\n\
         \x20\x20props\n\
         \x20\x20\x20\x20label: string\n\
         \x20\x20\x20\x20variant: string\n\
         \x20\x20state selected = false\n\
         \x20\x20derive tone = (\n\
         \x20\x20\x20\x20variant == \"primary\" ? \"P\" :\n\
         \x20\x20\x20\x20variant == \"secondary\" ? \"S\" :\n\
         \x20\x20\x20\x20variant == \"success\" ? \"OK\" :\n\
         \x20\x20\x20\x20variant == \"warning\" ? \"W\" :\n\
         \x20\x20\x20\x20variant == \"danger\" ? \"D\" :\n\
         \x20\x20\x20\x20variant == \"info\" ? \"I\" : \"M\")\n\
         \x20\x20derive summary = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`\n\
         \x20\x20action toggle\n\
         \x20\x20\x20\x20selected = !selected\n\
         \x20\x20view\n\
         \x20\x20\x20\x20column\n\
         \x20\x20\x20\x20\x20\x20text summary testId=\"label\"\n\
         \x20\x20\x20\x20\x20\x20button \"Toggle\" press=toggle testId=\"toggle\" width=96\n",
    );

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    write_app(dir.path(), "ColdHoist", &src);

    let built = build_with_cold_entries(
        &Build {
            app: dir.path().to_path_buf(),
            out: out.clone(),
            development: false,
            fragment: None,
        },
        ColdEntries::CompareDeferred,
    );
    assert_eq!(
        built.exit_code, 0,
        "cold multi-route component build refused: {:?}",
        built.findings
    );

    let regions = &built.result["regions"];
    let cont_rel = regions["continuation"]
        .as_str()
        .expect("shared continuation chunk must be emitted")
        .trim_start_matches('/');
    let cont_js = std::fs::read_to_string(out.join(cont_rel)).unwrap();

    // Shared chunk defines `$cmp0` ONCE as a sibling top-level function.
    assert_eq!(
        cont_js.matches("function $cmp0(").count(),
        1,
        "shared continuation chunk must define $cmp0 exactly once"
    );
    let cont_spans = measure_chunk_spans(&cont_js).expect("continuation chunk parses");
    check_chunk_ratchets(cont_js.len(), &cont_spans)
        .expect("shared continuation chunk must satisfy hoisting ratchets");

    // Each cold sibling route template chunk (>= 4,096 B) imports `$cmp0` from `$c`
    // without duplicating `$cmp0` and passes both hoisting ratchets.
    for route in ["home", "alpha", "beta"] {
        let tmpl_rel = regions["templates"][route]
            .as_str()
            .unwrap_or_else(|| panic!("missing template chunk for {route}"))
            .trim_start_matches('/');
        let tmpl_js = std::fs::read_to_string(out.join(tmpl_rel)).unwrap();
        assert!(
            tmpl_js.len() >= HOIST_THRESHOLD_BYTES,
            "route {route} chunk ({} B) should exercise the >= 4,096 B hoisting threshold",
            tmpl_js.len()
        );
        assert_eq!(
            tmpl_js.matches("function $cmp0(").count(),
            0,
            "cold sibling chunk for {route} must NOT duplicate $cmp0"
        );
        assert!(
            tmpl_js.contains("$cmp0"),
            "cold sibling chunk for {route} must reference hoisted $cmp0 via $c"
        );
        let spans = measure_chunk_spans(&tmpl_js)
            .unwrap_or_else(|e| panic!("template chunk {route} failed parse: {e}\n{tmpl_js}"));
        let pct = check_chunk_ratchets(tmpl_js.len(), &spans)
            .unwrap_or_else(|e| panic!("template chunk {route} failed ratchet: {e:?}"));
        assert!(pct <= MAX_BODY_SPAN_RATIO_PERCENT);
    }
}

#[test]
fn static_slot_fill_refs_render_parent_scoped_fills_without_runtime_closures() {
    let src = "\
component App
  state count = 42
  action bump
    count = count + 1
  view
    column
      button \"Bump\" press=bump testId=\"bump\"
      Card(title=\"Stats\")
        text `Total: ${count}` testId=\"fill-a\"
      Card(title=\"Summary\")
        text `Count: ${count}` testId=\"fill-b\"

component Card
  props
    title: string
  slot
  view
    column
      text title testId=\"heading\"
      children
";
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    write_app(dir.path(), "SlotCards", src);

    let built = build(&Build {
        app: dir.path().to_path_buf(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        built.exit_code, 0,
        "slot-bearing Card web build refused: {:?}",
        built.findings
    );

    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let js = extract_inline_script(&html);

    // 1. Single compiled helper accepting `$slots` directly (no runtime thunk/closure invocation).
    assert_eq!(
        js.matches("function $cmp0(k,$p,$slots)").count(),
        1,
        "js:\n{js}"
    );
    assert!(
        js.contains("children:$slots||[]"),
        "slot placeholder should splice $slots directly without calling a closure:\n{js}"
    );
    assert!(
        !js.contains("$slots()"),
        "static slot_fill_refs must NOT invoke runtime closures"
    );

    // 2. Both call sites pass parent-scoped fill arrays reading parent state `s0` directly.
    assert_eq!(js.matches("...$cmp0(").count(), 2);
    assert!(js.contains("Total: "));
    assert!(js.contains("Count: "));
    assert!(js.contains("fill-a"));
    assert!(js.contains("fill-b"));

    // 3. Valid JS passing chunk ratchets.
    let spans = measure_chunk_spans(&js).expect("slot-fill JS parses cleanly");
    check_chunk_ratchets(js.len(), &spans).expect("slot-fill JS passes ratchets");
}

#[test]
fn bounded_literal_specialization_deduplicates_small_pure_leaves() {
    let src = "\
component App
  state n = 0
  action inc
    n = n + 1
  view
    column
      button \"Inc\" press=inc
      text `${n}`
      Tag(label=\"alpha-tag-long-literal-prop\", kind=\"ok-status-badge\")
      Tag(label=\"alpha-tag-long-literal-prop\", kind=\"ok-status-badge\")
      Tag(label=\"alpha-tag-long-literal-prop\", kind=\"ok-status-badge\")
      Tag(label=\"beta-tag-long-literal-prop\", kind=\"warn-status-badge\")
      Tag(label=\"beta-tag-long-literal-prop\", kind=\"warn-status-badge\")
      Tag(label=\"beta-tag-long-literal-prop\", kind=\"warn-status-badge\")

component Tag
  props
    label: string
    kind: string
  view
    text `${kind}:${label}`
";
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    write_app(dir.path(), "SpecLeaves", src);

    let built = build(&Build {
        app: dir.path().to_path_buf(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        built.exit_code, 0,
        "bounded specialization build refused: {:?}",
        built.findings
    );

    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let js = extract_inline_script(&html);

    // Deduplicated: 6 call sites with 2 unique literal tuples emit at most 2 specialized helpers
    // (`$cs0`, `$cs1`), each <= 512 raw UTF-8 JS bytes.
    assert_eq!(js.matches("function $cs0(k)").count(), 1, "js:\n{js}");
    assert_eq!(js.matches("function $cs1(k)").count(), 1, "js:\n{js}");
    assert_eq!(js.matches("function $cs2(k)").count(), 0, "js:\n{js}");
    for name in ["function $cs0(k)", "function $cs1(k)"] {
        let start = js.find(name).unwrap();
        let rest = &js[start..];
        let end = rest.find("}").unwrap() + 1;
        assert!(
            end <= MAX_SPECIALIZED_BODY_BYTES,
            "{name} exceeded {MAX_SPECIALIZED_BODY_BYTES} B: {end} B"
        );
    }
    let spans = measure_chunk_spans(&js).expect("specialized JS parses cleanly");
    check_chunk_ratchets(js.len(), &spans).expect("specialized JS passes ratchets");
}
