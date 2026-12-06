//! End-to-end compile + VM execution tests for Contract vNext Slice 2A (`LLP 1217.000` D5):
//! view-local `let`, bounded list & math methods, shape defaults & inferred record literals,
//! composable parameterized `style`, conditional handlers, multi-section virtualized `list`,
//! and `warn-border-width-no-style`.

use exact_kernel::{Kernel, PropId, PropValue, StyleId, ViewId};
use exact_plan::Value;
use exact_runner::{DataError, DataSource, Event, Runner};

struct EmptySource;
impl DataSource for EmptySource {
    fn query(&mut self, _: &str, _: &[Value]) -> Result<Value, DataError> {
        Ok(Value::list(Vec::new()))
    }
}

fn boot(src: &str) -> Runner<EmptySource> {
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    Runner::boot(
        plan,
        EmptySource,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap_or_else(|e| panic!("boot failed: {e:?}"))
}

fn find_view(r: &Runner<EmptySource>, target: &str) -> ViewId {
    fn walk(r: &Runner<EmptySource>, view: ViewId, target: &str) -> Option<ViewId> {
        let node = r.kernel().node(view)?;
        if let Some(PropValue::Str(s)) = node.props.get(PropId::TestId) {
            if s.as_str() == target {
                return Some(view);
            }
        }
        for child in node.children() {
            if let Some(found) = walk(r, child, target) {
                return Some(found);
            }
        }
        None
    }
    r.roots()
        .into_iter()
        .find_map(|root| walk(r, root, target))
        .unwrap_or_else(|| panic!("missing testId `{target}`"))
}

fn text_by_id(r: &Runner<EmptySource>, id: &str) -> String {
    let view = find_view(r, id);
    let node = r.kernel().node(view).unwrap();
    match node.props.get(PropId::Text) {
        Some(PropValue::Str(s)) => s.to_string(),
        _ => String::new(),
    }
}

#[test]
fn view_let_list_methods_math_and_records_run_end_to_end() {
    let src = r#"shape Item
  id: string
  score: number
  featured: bool = false

shape Other
  id: string
  score: number

component App
  state items: Item[] = [
    { id: "a", score: 3 },
    { id: "b", score: 1, featured: true },
    { id: "c", score: 2 }
  ]
  state nums = [10, 20, 30]
  state raw = -15
  derive total = nums.sum()
  derive firstScore = match items.first()
    some(x) => x.score
    none => 0
  derive foundId = match items.find(x => x.featured)
    some(x) => x.id
    none => "none"
  derive foundIdx = items.findIndex(x => x.id == "c")
  derive hasBig = nums.some(x => x > 25)
  derive allPos = nums.every(x => x > 0)
  derive sortedIds = items.toSorted(x => x.score).map(x => x.id).join(",")
  derive revNums = nums.toReversed().map(x => x.toString()).join(",")
  derive expanded = [1, 2].flatMap(x => [x, x * 10]).map(x => x.toString()).join(",")
  derive mag = abs(raw)
  derive bounded = clamp(raw, -10, 10)
  action addItem
    let id = "d"
    let next: Item = { id, score: 4 }
    items = items.concat([next])
  view
    column
      let summary = `${total}|${firstScore}|${foundId}|${foundIdx}|${hasBig}|${allPos}`
      let detail = `${sortedIds}|${revNums}|${expanded}|${mag}|${bounded}|${items.length}`
      text(summary, testId="summary")
      text(detail, testId="detail")
"#;
    let mut r = boot(src);
    assert_eq!(text_by_id(&r, "summary"), "60|3|b|2|true|true");
    assert_eq!(
        text_by_id(&r, "detail"),
        "b,c,a|30,20,10|1,10,2,20|15|-10|3"
    );
    r.act("addItem", vec![]).unwrap();
    assert_eq!(
        text_by_id(&r, "detail"),
        "b,c,a,d|30,20,10|1,10,2,20|15|-10|4"
    );
}

#[test]
fn composable_parameterized_styles_and_conditional_handlers() {
    let src = r##"style baseChip
  padding = 8
  border-radius = 6
  background-color = "#eeeeee"

style activeChip
  background-color = "#111111"

style tinted(on: bool, fg: string = "#ffffff")
  color = on ? fg : "#333333"

component App
  state mode = false
  state enabled = true
  state count = 0
  state draft = ""
  action add(n: number)
    count = count + n
  action sub(n: number)
    count = count - n
  action setDraft(v: string)
    draft = v
  action flipMode
    mode = !mode
  action disable
    enabled = false
  view
    column
      box(
        style=[baseChip, mode ? activeChip : none, tinted(mode)],
        testId="chip"
      )
        text(`${count}:${draft}`, testId="out")
      button(
        "Go",
        testId="go",
        press=(mode ? add(10) : sub(3))
      )
      button(
        "Guarded",
        testId="guarded",
        press=(enabled ? add(1) : none)
      )
      input(
        type="text",
        aria-label="Draft",
        value=draft,
        testId="field",
        input=(enabled ? setDraft : none)
      )
"##;
    let mut r = boot(src);
    // Check style composition on `chip`: padding=8 from baseChip, background=#eeeeee when !mode
    let chip_view = find_view(&r, "chip");
    let chip = r.kernel().node(chip_view).unwrap();
    assert_eq!(
        format!("{:?}", chip.style.get(StyleId::PaddingTop)),
        "Dimension(Points(8.0))",
        "baseChip padding should apply"
    );
    assert_eq!(text_by_id(&r, "out"), "0:");

    // Fire conditional press when mode=false -> sub(3)
    let go = find_view(&r, "go");
    r.dispatch(go, Event::Press).unwrap();
    assert_eq!(text_by_id(&r, "out"), "-3:");

    // Flip mode -> mode=true -> press runs add(10)
    r.act("flipMode", vec![]).unwrap();
    let go = find_view(&r, "go");
    r.dispatch(go, Event::Press).unwrap();
    assert_eq!(text_by_id(&r, "out"), "7:");

    // Fire guarded press & input while enabled=true
    let guarded = find_view(&r, "guarded");
    r.dispatch(guarded, Event::Press).unwrap();
    let field = find_view(&r, "field");
    r.dispatch(field, Event::Input("hi".into())).unwrap();
    assert_eq!(text_by_id(&r, "out"), "8:hi");

    // Disable -> press & input become no-ops
    r.act("disable", vec![]).unwrap();
    let guarded = find_view(&r, "guarded");
    r.dispatch(guarded, Event::Press).unwrap();
    let field = find_view(&r, "field");
    r.dispatch(field, Event::Input("ignored".into())).unwrap();
    assert_eq!(text_by_id(&r, "out"), "8:hi");
}

#[test]
fn multi_section_virtualized_list_runs_and_updates_sections() {
    let src = r#"shape Entry
  id: string
  label: string

component App
  state pinned: Entry[] = [Entry(id="p1", label="Pin1")]
  state items: Entry[] = [Entry(id="i1", label="Row1"), Entry(id="i2", label="Row2")]
  state loading = false
  action setLoading
    loading = true
  view
    list(virtualized=true, height=400, testId="vlist")
      box(testId="hdr")
        text("Header", testId="hdr-txt")
      for p in pinned key=p.id
        box
          text(p.label, testId=`pin-${p.id}`)
      if loading
        box
          text("Loading...", testId="loading-txt")
      for x, idx in items key=x.id
        box
          text(`${idx}:${x.label}`, testId=`row-${x.id}`)
      box(testId="ftr")
        text("Footer", testId="ftr-txt")
"#;
    let mut r = boot(src);
    assert_eq!(text_by_id(&r, "hdr-txt"), "Header");
    assert_eq!(text_by_id(&r, "pin-p1"), "Pin1");
    assert_eq!(text_by_id(&r, "row-i1"), "0:Row1");
    assert_eq!(text_by_id(&r, "row-i2"), "1:Row2");
    assert_eq!(text_by_id(&r, "ftr-txt"), "Footer");
    assert!(r.kernel().find_by_test_id("loading-txt").is_empty());

    r.act("setLoading", vec![]).unwrap();
    assert_eq!(text_by_id(&r, "loading-txt"), "Loading...");
}

#[test]
fn border_width_without_border_style_emits_warning() {
    let bad = r##"component App
  view
    box(border-width=1, border-color="#cccccc")
      text("hi")
"##;
    let good = r##"component App
  view
    box(border-width=1, border-style="solid", border-color="#cccccc")
      text("hi")
"##;
    let (bad_plan, bad_warns) = contract::compile_warned(bad);
    assert!(bad_plan.is_ok(), "{bad_plan:?}");
    assert!(
        bad_warns
            .iter()
            .any(|w| w.id == "warn-border-width-no-style"),
        "expected warn-border-width-no-style, got {bad_warns:?}"
    );

    let (good_plan, good_warns) = contract::compile_warned(good);
    assert!(good_plan.is_ok(), "{good_plan:?}");
    assert!(
        !good_warns
            .iter()
            .any(|w| w.id == "warn-border-width-no-style"),
        "unexpected warning when border-style set: {good_warns:?}"
    );
}

#[test]
fn reduce_pow_sqrt_parse_json_and_map_set_run_end_to_end() {
    let src = r##"shape Config
  host: string
  port: number
  tag: string?

component App
  state nums = [2, 3, 4]
  state jsonText = "{\"host\":\"api\",\"port\":8080}"
  state badJson = "{\"host\":\"api\",\"port\":\"nope\"}"
  state scores: Map<string, number> = Map.empty()
  state tags: Set<string> = Set.from(["b", "a", "b", "c"])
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
  derive entriesSummary = scores.entries().map(e => `${e.key}=${e.value}`).join(";")
  derive setSummary = `${tags.size}|${tags.values().join(",")}|${tags.has("a")}|${tags.has("z")}`
  action mutate
    scores = scores.set("a", 1).set("b", 2).set("c", 3).set("b", 20).delete("a")
    tags = tags.add("a").add("d").delete("b")
  view
    column
      text(`${prod}|${weighted}|${p}|${s}`, testId="math")
      text(`${parsedOk}|${parsedBad}`, testId="json")
      text(mapSummary, testId="map")
      text(entriesSummary, testId="entries")
      text(setSummary, testId="set")
"##;
    let plan = contract::compile(src).unwrap_or_else(|e| panic!("compile failed: {e}"));
    // Uses vNext opcodes -> encodes under VNEXT_FORMAT_DIGEST and round-trips cleanly!
    let encoded = plan.encode();
    assert_eq!(
        &encoded[8..16],
        &exact_plan::VNEXT_FORMAT_DIGEST.to_le_bytes(),
        "vNext plan should stamp VNEXT_FORMAT_DIGEST"
    );
    let decoded = exact_plan::Plan::decode(&encoded).expect("vNext plan decodes cleanly");
    let mut r = Runner::boot(
        decoded,
        EmptySource,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("boot");

    assert_eq!(text_by_id(&r, "math"), "24|20|1024|9");
    assert_eq!(text_by_id(&r, "json"), "api:8080:none|rejected");
    assert_eq!(text_by_id(&r, "map"), "0|||-1|false");
    assert_eq!(text_by_id(&r, "entries"), "");
    assert_eq!(text_by_id(&r, "set"), "3|b,a,c|true|false");

    r.act("mutate", vec![]).unwrap();
    // Insertion order preserved on update ("b" stays before "c" after "a" deleted)!
    assert_eq!(text_by_id(&r, "map"), "2|b,c|20,3|20|false");
    assert_eq!(text_by_id(&r, "entries"), "b=20;c=3");
    assert_eq!(text_by_id(&r, "set"), "3|a,c,d|true|false");
}
