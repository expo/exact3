//! End-to-end Rust VM + Static Web JS (`P11` & `P9`) parity tests for Contract vNext Slice 2
//! (`LLP 1216.000` D5): `.reduce`, `pow`, `sqrt`, `parseJson<T>`, `Map<K, V>`, `Set<T>`,
//! composable `style`, conditional handlers, and zero-byte cost on `apps/hello`.

use std::path::PathBuf;
use std::process::Command;

fn build_web(name: &str, src: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    std::fs::copy(
        root.join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .expect("copy app.json");
    std::fs::write(dir.path().join("app.contract"), src).expect("write contract");
    let out = dir.path().join("dist");
    let env = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().to_path_buf(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env.exit_code, 0,
        "web build failed for {name}: {:?}",
        env.findings
    );
    let html = std::fs::read_to_string(out.join("index.html")).expect("read index.html");
    (dir, html)
}

#[test]
fn hello_emits_zero_vnext_helper_bytes() {
    let hello = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    let out_dir = tempfile::tempdir().expect("tempdir");
    let out = out_dir.path().join("site");
    let env = exact_static_web::build(&exact_static_web::Build {
        app: hello,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(env.exit_code, 0, "{:?}", env.findings);
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(!html.contains("<script"), "hello must emit 0 script bytes");
    assert!(
        !html.contains("$parseJson"),
        "hello must not carry $parseJson"
    );
}

#[test]
fn vnext_slice_2_publishes_and_matches_rust_vm_in_bun() {
    let src = r##"shape Config
  host: string
  port: number
  tag: string?

style basePill
  padding = 6
  border-radius = 4

style hiPill(on: bool)
  opacity = on ? 1 : 0.5

component App
  state nums = [2, 3, 4]
  state jsonText = "{\"host\":\"api\",\"port\":8080}"
  state badJson = "{\"host\":\"api\",\"port\":\"nope\"}"
  state scores: Map<string, number> = Map.empty()
  state tags: Set<string> = Set.from(["b", "a", "b", "c"])
  state flipped = false
  derive prod = nums.reduce(1, (acc, x) => acc * x)
  derive weighted = nums.reduce(0, (acc, x, i) => acc + x * (i + 1))
  derive p = pow(2, 10)
  derive s = sqrt(81)
  derive parsedOk = match parseJson<Config>(jsonText)
    some(c) => `${c.host}:${c.port}:${c.tag ?? "none"}`
    none => "bad"
  derive parsedBad = match parseJson<Config>(badJson)
    some(_) => "ok"
    none => "rejected"
  derive mapSummary = `${scores.size}|${scores.keys().join(",")}|${scores.values().map(v => v.toString()).join(",")}|${scores.get("b") ?? -1}|${scores.has("a")}`
  derive setSummary = `${tags.size}|${tags.values().join(",")}|${tags.has("a")}|${tags.has("z")}`
  action mutate
    scores = scores.set("a", 1).set("b", 2).set("c", 3).set("b", 20).delete("a")
    tags = tags.add("a").add("d").delete("b")
    flipped = true
  view
    column
      let banner = `${prod}|${weighted}|${p}|${s}`
      box(style=[basePill, hiPill(flipped)])
        text(banner, testId="math")
        text(`${parsedOk}|${parsedBad}`, testId="json")
        text(mapSummary, testId="map")
        text(setSummary, testId="set")
      button("Run", testId="run", press=(flipped ? none : mutate))
"##;
    let (_tmp, html) = build_web("vnext-slice-2", src);

    // 1. Static SSR HTML matches Rust VM initial render verbatim!
    assert!(html.contains("24|20|1024|9"), "missing math SSR in {html}");
    assert!(
        html.contains("api:8080:none|rejected"),
        "missing parseJson SSR in {html}"
    );
    assert!(html.contains("0|||-1|false"), "missing map SSR in {html}");
    assert!(
        html.contains("3|b,a,c|true|false"),
        "missing set SSR in {html}"
    );
    assert!(
        html.contains("$parseJson"),
        "interactive page using parseJson<T> should emit $parseJson helper"
    );

    // 2. Verify emitted JS parses cleanly and `$parseJson` matches Rust VM strict rules in Bun!
    let script = html
        .split("<script")
        .skip(1)
        .filter_map(|s| s.split_once('>').map(|(_, rest)| rest))
        .filter_map(|s| s.split("</script>").next())
        .find(|s| s.contains("$parseJson"))
        .expect("script containing $parseJson");
    // Extract the `$parseJson` definition and test strict schema cases directly in Bun.
    let check_js = format!(
        r#"
// Syntax-check the entire generated page script with new Function:
new Function({script_json});
const helperStart = {script_json}.indexOf('const $bad=');
const helperEnd = {script_json}.indexOf('return r===$bad?null:r}};', helperStart);
if (helperStart < 0 || helperEnd < 0) throw Error('missing $parseJson helper');
const helperSrc = {script_json}.slice(helperStart, helperEnd + 'return r===$bad?null:r}};'.length);
const fn = new Function(helperSrc + ' return $parseJson;')();
const cfg = ['r', ['host', 's'], ['port', 'n'], ['tag', ['o', 's']]];
const ok = fn('{{"host":"api","port":8080}}', cfg);
if (!Array.isArray(ok) || ok[0] !== 'api' || ok[1] !== 8080 || ok[2] !== null) {{
  throw Error('unexpected ok decode: ' + JSON.stringify(ok));
}}
const bad = fn('{{"host":"api","port":"nope"}}', cfg);
if (bad !== null) throw Error('expected null for bad port, got: ' + JSON.stringify(bad));
const missingReq = fn('{{"host":"api"}}', cfg);
if (missingReq !== null) throw Error('expected null for missing required port');
const withTag = fn('{{"host":"api","port":443,"tag":"v2"}}', cfg);
if (!Array.isArray(withTag) || withTag[2] !== 'v2') throw Error('unexpected tag decode');
console.log('P11_OK');
"#,
        script_json = serde_json::to_string(script).unwrap(),
    );
    let out = Command::new("bun")
        .args(["-e", &check_js])
        .output()
        .expect("run bun");
    assert!(
        out.status.success(),
        "bun parity check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("P11_OK"));
}
