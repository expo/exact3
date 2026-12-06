use exact_android::{launch_urls, FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use exact_scene::flag;
#[cfg(not(exact_core_product))]
use exact_scene_images as exact_scene;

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

const DECLARATIVE_MODAL_APP: &str = r##"
routes nav
  notes "/" NotesList
    compose "/notes/new" modal Compose
    note "/notes/:id: uint" NoteDetail
  redirect "/n/:id: uint" -> note status=301
  notfound NotFound

component App
  action openCompose
    nav = push(nav, "/notes/new")
  action openNote
    nav = push(nav, path("note", 7))
  action resetHome
    nav = reset(nav, "/")
  view
    column width="100%" height="100%" background-color="#ffffff"
      button press=openCompose testId="open-compose"
        text "Compose"
      button press=openNote testId="open-note"
        text "Open 7"
      button press=resetHome testId="reset-home"
        text "Reset"
      outlet

component NotesList
  view
    text "Notes Home" testId="notes-home"

component Compose
  view
    text "Compose Modal" testId="compose-modal"

component NoteDetail
  props
    id: number
  view
    text `Note ${id}` testId="note-detail"

component NotFound
  view
    text "404"
"##;

fn find_text_in(snap: &exact_scene::Snapshot, id: u32, needle: &str) -> Option<u32> {
    if let Some((_, text)) = snap.row::<exact_scene::Text>(id) {
        if text.as_str() == needle {
            return Some(id);
        }
    }
    let item = snap.item(id)?;
    for &c in &item.children {
        if let Some(found) = find_text_in(snap, c, needle) {
            return Some(found);
        }
    }
    None
}

fn find_text_node(session: &Session, needle: &str) -> Option<u32> {
    session
        .roots()
        .iter()
        .copied()
        .find_map(|root| find_text_in(session.snapshot(), root, needle))
}

#[test]
fn declarative_modal_and_reset_routes_publish_and_toggle_inert_entries() {
    let plan = compile_plan(DECLARATIVE_MODAL_APP);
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
    let rev = read_u64(&whole, &mut off);
    assert_eq!(whole[12], 1, "first revision is whole");
    assert!(
        find_text_node(&session, "Notes Home").is_some(),
        "initial home route mounts"
    );

    let compose_text = find_text_node(&session, "Compose").expect("compose button text");
    let compose_btn = session
        .snapshot()
        .parent(compose_text)
        .expect("compose button parent");
    let compose_gen = session
        .snapshot()
        .item(compose_btn)
        .unwrap()
        .node
        .generation;
    assert!(session.press(rev, compose_btn, compose_gen, 10));
    let modal_delta = session.take_delta().expect("modal push delta").to_vec();
    assert_eq!(modal_delta[12], 0, "modal push publishes incremental delta");
    assert!(
        find_text_node(&session, "Compose Modal").is_some(),
        "modal route mounts"
    );

    // Back dismisses the modal back to Notes Home.
    assert!(session.back(20), "back failed: {:?}", session.last_error());
    let back_delta = session.take_delta().expect("modal back delta").to_vec();
    let mut off = 0;
    let rev = read_u64(&back_delta, &mut off);
    assert_eq!(back_delta[12], 0, "back publishes incremental delta");
    assert!(
        find_text_node(&session, "Compose Modal").is_none(),
        "back removes modal route"
    );
    assert!(
        find_text_node(&session, "Notes Home").is_some(),
        "home route remains mounted after modal dismiss"
    );

    // Push typed uint detail route `/notes/7`, then reset back to `/`.
    let open_text = find_text_node(&session, "Open 7").expect("open button text");
    let open_btn = session
        .snapshot()
        .parent(open_text)
        .expect("open button parent");
    let open_gen = session.snapshot().item(open_btn).unwrap().node.generation;
    assert!(session.press(rev, open_btn, open_gen, 30));
    let detail_delta = session.take_delta().expect("detail push delta").to_vec();
    let mut off = 0;
    let rev = read_u64(&detail_delta, &mut off);
    assert!(
        find_text_node(&session, "Note 7").is_some(),
        "typed uint detail route renders parsed id"
    );

    let reset_text = find_text_node(&session, "Reset").expect("reset button text");
    let reset_btn = session
        .snapshot()
        .parent(reset_text)
        .expect("reset button parent");
    let reset_gen = session.snapshot().item(reset_btn).unwrap().node.generation;
    assert!(session.press(rev, reset_btn, reset_gen, 40));
    let _ = session.take_delta().expect("reset delta");
    assert!(
        find_text_node(&session, "Note 7").is_none(),
        "reset removes detail route"
    );
    assert!(
        find_text_node(&session, "Notes Home").is_some(),
        "reset restores home route"
    );
}
