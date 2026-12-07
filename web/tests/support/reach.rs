const _: &str = include_str!("../../ratchets/reach_helper.toml");
use super::*;
use exact_runner::{CollectionFeedback, RowMeasurement, Runner};
use serde_json::json;
const REACH: &str = include_str!("../../../apps/web-fixture/reach/app.contract");

#[test]
fn reach_fixture_publishes_all_three_properties_and_edge() {
    let (_, result) = build_source(REACH);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
}
fn boundary_source(margin: &str) -> String {
    format!(
        r#"source dummy() as shape string[]
  url "https://paging.example/unused"

component App
  state n = 200
  state ends = 0
  resource unused = dummy() as shape string[] else empty()
  action hit
    ends = ends + 1
  action grow
    n = n + 20
  action growOne
    n = n + 1
  view
    column
      list virtualized=true estimated-item-height=32 reach-margin="{margin}" reachend=hit height=320 width=640 overflow-y="auto" testId="pages"
        for i in range(n) key=i
          text `${{i + 0}}` height=32 id=`row-${{i + 0}}`
      text `${{ends}}` testId="ends"
      button press=grow testId="grow"
        text "Grow"
      button press=growOne testId="grow-one"
        text "Grow one"
"#
    )
}

fn containment(source: &str, row_style: &str) -> String {
    events::replace_once(source, row_style, &format!("min-height=0 {row_style}")).unwrap()
}

fn reach_document(source: &str) -> String {
    let (temp, result) = build_source(source);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    std::fs::read_to_string(temp.path().join("site/index.html")).unwrap()
}
fn send(r: &mut Runner<Held>, offset: f64) {
    let c = r.collections().remove(0);
    let result = r
        .collection_feedback(CollectionFeedback {
            view: c.view,
            revision: c.revision,
            scroll_sequence: c.scroll_sequence + 1,
            offset,
            port_main: 320.,
            port_cross: 640.,
            cross: 640.,
            padding: [0.; 2],
            measurements: c
                .rows
                .iter()
                .map(|row| RowMeasurement {
                    view: row.view,
                    epoch: row.epoch,
                    size: 32.,
                })
                .collect(),
            focus_view: None,
            interaction_view: None,
        })
        .unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
}
#[test]
fn reach_boundary_and_growth_cases() {
    let mut cases = vec![];
    for (margin, boundary) in [
        ("0px", 6048.),
        ("100%", 5728.),
        ("0px 50%", 5888.),
        ("0px 160px", 5888.),
    ] {
        let source = boundary_source(margin);
        let mut r = Runner::boot(
            contract::compile(&source).unwrap(),
            Held,
            exact_kernel::Kernel::with_monospace(),
            Default::default(),
            "/",
        )
        .unwrap();
        let mut counts = vec![];
        for offset in [1000., boundary, boundary + 1., boundary + 2.] {
            send(&mut r, offset);
            counts.push(r.slot("ends").unwrap().as_number().unwrap());
        }
        r.act("grow", vec![]).unwrap();
        for offset in [boundary + 2., boundary + 641., boundary + 642.] {
            send(&mut r, offset);
            counts.push(r.slot("ends").unwrap().as_number().unwrap());
        }
        send(&mut r, boundary + 700.);
        counts.push(r.slot("ends").unwrap().as_number().unwrap());
        r.act("growOne", vec![]).unwrap();
        for offset in [boundary + 700., boundary + 701., 1000., boundary + 700.] {
            send(&mut r, offset);
            send(&mut r, offset);
            counts.push(r.slot("ends").unwrap().as_number().unwrap());
        }
        assert_eq!(counts, vec![0., 0., 1., 1., 1., 2., 2., 2., 3., 3., 3., 4.]);
        cases.push(json!({"margin":margin,"boundary":boundary,"counts":counts,
            "html":reach_document(&source),"contained_html":reach_document(&containment(&source,"height=32 id="))}));
    }
    let source =
        events::replace_once(&boundary_source("0px"), "estimated-item-height=32 ", "").unwrap();
    cases[0]["default_html"] = json!(reach_document(&containment(&source, "height=32 id=")));
    if let Some(path) = std::env::var_os("EXACT_REACH_CASES") {
        std::fs::write(path, serde_json::to_vec(&cases).unwrap()).unwrap();
    }
}
fn helper_cases(cases: &serde_json::Value) -> bool {
    use std::io::Write;
    let mut child = std::process::Command::new("bun")
        .arg(root().join("web/tests/reach-page.mjs"))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(cases.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let rows: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        rows.as_array().unwrap().len(),
        4,
        "accepted geometry case floor"
    );
    rows.as_array()
        .unwrap()
        .iter()
        .all(|row| row["seen"] == row["expected"])
}
#[test]
fn seeded_reach_comparison_refuses_duplicate_growth_and_margin_defects() {
    let mut cases = vec![];
    for (margin, boundary) in [
        ("0px", 6048.),
        ("100%", 5728.),
        ("0px 50%", 5888.),
        ("0px 160px", 5888.),
    ] {
        let html = reach_document(&containment(&boundary_source(margin), "height=32 id="));
        cases.push(
            json!({"html":html,"margin":margin,"boundary":boundary,"counts":[0,0,1,1,1,2,2,2,3,3,3,4]}),
        );
    }
    let cases = json!(cases);
    assert!(helper_cases(&cases));
    for (name, from, to) in [
        ("every scroll event", "if(within&&armed)", "if(within)"),
        ("never rearms on exit", "if(!within)armed=true;", ""),
        (
            "repeats without leaving the band",
            "if(!within)armed=true;",
            "armed=true;",
        ),
        (
            "growth while still in band never rearms",
            "if(!len||end&&n.contains(end)&&(end!==last||len>size))armed=true;",
            "if(!len)armed=true;",
        ),
        ("margin ignored", "after=px(parts[1]||parts[0])", "after=0"),
    ] {
        let mut seeded = cases.clone();
        for case in seeded.as_array_mut().unwrap() {
            case["html"] =
                json!(events::replace_once(case["html"].as_str().unwrap(), from, to).unwrap());
        }
        assert!(!helper_cases(&seeded), "seed accepted: {name}");
        println!("REACH_SEED_REFUSED={name}");
    }
}
fn page_rows(count: usize) -> serde_json::Value {
    json!((0..count)
        .map(|i| json!({"id":i.to_string(),"title":format!("Row {i}"),"final":count==60}))
        .collect::<Vec<_>>())
}
fn journey_feedback<D: exact_runner::DataSource>(r: &mut Runner<D>, offset: f64) {
    let c = r.collections().remove(0);
    let result = r
        .collection_feedback(CollectionFeedback {
            view: c.view,
            revision: c.revision,
            scroll_sequence: c.scroll_sequence + 1,
            offset,
            port_main: 200.,
            port_cross: 320.,
            cross: 320.,
            padding: [0.; 2],
            measurements: c
                .rows
                .iter()
                .map(|row| RowMeasurement {
                    view: row.view,
                    epoch: row.epoch,
                    size: 40.,
                })
                .collect(),
            focus_view: None,
            interaction_view: None,
        })
        .unwrap();
    assert!(result.error.is_none(), "{:?}", result.error);
}
fn journey_state<D: exact_runner::DataSource>(r: &Runner<D>) -> String {
    let k = r.kernel();
    let id = k.find_by_test_id("state")[0];
    k.node_by_key(id)
        .unwrap()
        .props
        .str(exact_kernel::PropId::Text)
        .unwrap()
        .into()
}
#[test]
fn reach_served_journey_cases() {
    struct Declared;
    impl exact_runner::DataSource for Declared {
        fn query(
            &mut self,
            name: &str,
            _: &[exact_plan::Value],
        ) -> Result<exact_plan::Value, exact_runner::DataError> {
            Err(exact_runner::DataError::UnknownSource(name.into()))
        }
    }
    let mut r = Runner::boot(
        contract::compile(REACH).unwrap(),
        Declared,
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let mut states = vec![journey_state(&r)];
    let mut requests = r.take_requests();
    assert_eq!(requests.len(), 1);
    let mut count = 1;
    let steps = json!([{"rows":20},{"offset":460},{"offset":461},{"offset":462},{"status":500},{"offset":0},{"offset":461},{"rows":20},{"offset":462},{"offset":0},{"offset":461},{"rows":40},{"offset":1261},{"rows":60},{"offset":2061},{"offset":2062},{"offset":0},{"offset":2061}]);
    for step in steps.as_array().unwrap() {
        if let Some(offset) = step["offset"].as_f64() {
            journey_feedback(&mut r, offset);
            journey_feedback(&mut r, offset);
        } else {
            assert_eq!(
                requests.len(),
                1,
                "exactly one resource request before {step}"
            );
            let request = requests.remove(0);
            r.fulfill(
                request.ticket,
                exact_runner::Outcome::Response(exact_runner::Response {
                    status: step["status"].as_u64().unwrap_or(200) as u16,
                    headers: vec![],
                    body: serde_json::to_vec(&page_rows(
                        step["rows"].as_u64().unwrap_or(0) as usize
                    ))
                    .unwrap(),
                }),
            )
            .unwrap();
        }
        let work = r.take_requests();
        count += work.len();
        requests.extend(work);
        states.push(journey_state(&r));
    }
    assert_eq!(
        count, 5,
        "first, failed second, unchanged retry, second, third; no request past last"
    );
    assert!(requests.is_empty());
    let (temp, result) = build_source(REACH);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    if let Some(path) = std::env::var_os("EXACT_REACH_JOURNEY") {
        std::fs::write(
            path,
            json!({"html":html,"contained_html":reach_document(&containment(REACH,"height=40 testId=")),
                "steps":steps,"states":states,"requests":count}).to_string(),
        )
        .unwrap();
    }
    println!(
        "REACH_JOURNEY={}",
        json!({"states":states,"requests":count})
    );
}
#[test]
fn reach_mechanism_byte_reading() {
    use std::io::Write;
    let arithmetic = events::reach::runtime(false, true, false, (false, false), false, false, None);
    for (name, source) in [
        ("arithmetic", arithmetic.as_str()),
        ("observer", include_str!("../reach-observer.js")),
    ] {
        let mut encoded = vec![];
        {
            let mut writer = brotli::CompressorWriter::new(&mut encoded, 4096, 11, 22);
            writer.write_all(source.as_bytes()).unwrap();
        }
        println!(
            "REACH_MECHANISM={name}: {} raw, {} Brotli",
            source.len(),
            encoded.len()
        );
    }
}
fn compressed(bytes: &[u8]) -> usize {
    use std::io::Write;
    let mut out = vec![];
    {
        let mut writer = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
        writer.write_all(bytes).unwrap();
    }
    out.len()
}
fn growth(name: &str, raw: usize, brotli: usize) -> bool {
    let rows: toml::Value = recorded::ratchets();
    raw > rows[name]["raw"].as_integer().unwrap() as usize
        || brotli > rows[name]["brotli"].as_integer().unwrap() as usize
}
#[test]
fn reach_fixture_and_helper_cost() {
    let (temp, result) = build_source(REACH);
    assert_eq!(result.exit_code, 0);
    let html = std::fs::read_to_string(temp.path().join("site/index.html")).unwrap();
    let script = recorded::inline_scripts(&html);
    let raw = html.len();
    let brotli = compressed(html.as_bytes());
    let script_brotli = compressed(script.as_bytes());
    println!(
        "REACH_DOCUMENT={raw} raw, {brotli} Brotli; script {} raw, {} Brotli",
        script.len(),
        script_brotli
    );
    if std::env::var("EXACT_REACH_RECORD").as_deref() == Ok("1") {
        let path = root().join("web/ratchets/reach.toml");
        let mut record = std::fs::read_to_string(&path).unwrap();
        for (key, value) in [
            ("raw", raw),
            ("brotli", brotli),
            ("script", script.len()),
            ("script_brotli", script_brotli),
        ] {
            let anchor = record
                .lines()
                .find(|line| line.starts_with(&format!("{key} = ")))
                .unwrap();
            record = events::replace_once(&record, anchor, &format!("{key} = {value}")).unwrap();
        }
        std::fs::write(path, record).unwrap();
    }
    assert!(!growth("reach", raw, brotli));
    let limits: toml::Value = recorded::ratchets();
    assert!(script.len() <= limits["reach"]["script"].as_integer().unwrap() as usize);
    assert!(script_brotli <= limits["reach"]["script_brotli"].as_integer().unwrap() as usize);
    let helper = events::reach::runtime(false, true, false, (false, false), false, false, None);
    assert!(!growth(
        "reach_helper",
        helper.len(),
        compressed(helper.as_bytes())
    ));
}
#[test]
fn seeded_reach_byte_growth_fails_and_shrinkage_passes() {
    let rows: toml::Value = recorded::ratchets();
    for name in ["reach", "reach_helper"] {
        let raw = rows[name]["raw"].as_integer().unwrap() as usize;
        let brotli = rows[name]["brotli"].as_integer().unwrap() as usize;
        assert!(growth(name, raw + 1, 0));
        assert!(growth(name, 0, brotli + 1));
        assert!(!growth(name, 0, 0));
    }
}
