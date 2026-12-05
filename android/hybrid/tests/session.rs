use exact_android::{launch_urls, FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use exact_scene::flag;

const LIST_APP: &str = r##"
shape Row
  id: string
  title: string

source fetchRows() as shape Row[200]
  url "http://127.0.0.1:8787/rows"

component App
  resource rows = fetchRows() as shape Row[200] else empty()
  state taps = 0

  action bump
    taps = taps + 1

  view
    column width="100%" height="100%" background-color="#ffffff"
      button press=bump testId="bump-btn"
        text `Taps: ${taps}` testId="tap-count"
      list virtualized=true flex=1 min-height=0 width="100%" estimated-item-height=48 testId="main-list"
        for row in rows key=row.id
          column width="100%" height=48 padding=8 testId=`row-${row.id}`
            text row.title font-size=14 color="#0f172a"
"##;

fn compile_plan(source: &str) -> Vec<u8> {
    contract::compile(source)
        .expect("compile contract")
        .encode()
}

fn read_u32(bytes: &[u8], off: &mut usize) -> u32 {
    let v = u32::from_le_bytes(bytes[*off..*off + 4].try_into().unwrap());
    *off += 4;
    v
}

fn read_u64(bytes: &[u8], off: &mut usize) -> u64 {
    let v = u64::from_le_bytes(bytes[*off..*off + 8].try_into().unwrap());
    *off += 8;
    v
}

#[test]
fn boots_preloads_delivers_and_publishes_incremental_deltas() {
    let plan = compile_plan(LIST_APP);
    let urls = launch_urls(&plan, "/");
    assert_eq!(urls, vec!["http://127.0.0.1:8787/rows".to_string()]);

    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();

    let whole = session
        .take_delta()
        .expect("initial whole snapshot")
        .to_vec();
    let mut off = 0;
    let rev1 = read_u64(&whole, &mut off);
    let _gen1 = read_u32(&whole, &mut off);
    assert_eq!(whole[off], 1, "first revision is whole");
    assert!(rev1 >= 1);

    let reqs = session.take_http_requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url, "http://127.0.0.1:8787/rows");

    let rows: Vec<String> = (1..=120)
        .map(|i| format!(r#"{{"id":"r-{i}","title":"Item #{i}"}}"#))
        .collect();
    let body = format!("[{}]", rows.join(",")).into_bytes();
    assert!(session.complete_http(
        reqs[0].id,
        200,
        vec![("content-type".into(), "application/json".into())],
        body,
        10,
    ));

    let after_http = session
        .take_delta()
        .expect("delta after HTTP reply")
        .to_vec();
    let mut off = 0;
    let rev2 = read_u64(&after_http, &mut off);
    let _gen2 = read_u32(&after_http, &mut off);
    assert_eq!(after_http[off], 0, "second revision is incremental delta");
    assert!(rev2 > rev1);

    let list_id = session
        .roots()
        .iter()
        .copied()
        .find_map(|root| find_scroll(session.snapshot(), root))
        .expect("virtualized list mounted");
    assert!(session.scroll(list_id, 1.0, 15));
    let _ = session.take_delta();
    let quiet = session.quiet_interval(list_id);
    assert!(
        quiet.is_some_and(|(lo, hi)| lo < hi),
        "virtualized list exposes non-empty quiet scroll interval: {quiet:?}"
    );

    assert!(session.scroll(list_id, 1200.0, 20));
    let scrolled = session
        .take_delta()
        .expect("delta after scroll beyond quiet interval");
    assert_eq!(scrolled[12], 0, "scroll produces incremental delta");
}

fn find_scroll(snap: &exact_scene::Snapshot, id: u32) -> Option<u32> {
    let item = snap.item(id)?;
    if item.node.flags & flag::SCROLLS != 0 {
        return Some(id);
    }
    for &c in &item.children {
        if let Some(found) = find_scroll(snap, c) {
            return Some(found);
        }
    }
    None
}
