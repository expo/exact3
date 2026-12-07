use super::*;

fn find_scroll(snap: &Snapshot, id: u32) -> Option<u32> {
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

#[test]
fn seeded_dropped_quiet_interval_is_detected() {
    let src = r##"
shape Row
  id: string
  title: string

source fetchRows() as shape Row[200]
  url "http://127.0.0.1:8787/rows"

component App
  resource rows = fetchRows() as shape Row[200] else empty()
  view
    column width="100%" height="100%"
      list virtualized=true flex=1 min-height=0 width="100%" estimated-item-height=48
        for row in rows key=row.id
          column width="100%" height=48
            text row.title
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let _ = session.take_delta();
    let reqs = session.take_http_requests();
    let rows: Vec<String> = (1..=100)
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
    let _ = session.take_delta();
    let list_id = session
        .roots()
        .iter()
        .copied()
        .find_map(|root| find_scroll(session.snapshot(), root))
        .expect("list node");
    assert!(session.scroll(list_id, 1.0, 15));
    let _ = session.take_delta();
    assert!(session.quiet_interval(list_id).is_some());
    session.seed_drop_quiet_interval = true;
    assert!(session.quiet_interval(list_id).is_none());
}

#[test]
fn dark_mode_switches_light_dark_paint_and_refuses_seeded_ignore() {
    let src = r##"
component App
  view
    column width="100%" height="100%" background-color="Canvas"
      text "Theme" color="CanvasText"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let light_delta = session.take_delta().expect("initial light delta").to_vec();
    assert_eq!(light_delta[12], 1);
    assert!(session.set_dark(true), "dark toggle registers change");
    let dark_delta = session
        .take_delta()
        .expect("dark theme refresh delta")
        .to_vec();
    assert_eq!(dark_delta[12], 1, "theme flip emits whole refresh delta");
    assert_ne!(
        light_delta, dark_delta,
        "dark theme encodes distinct palette colors"
    );
    assert!(!session.set_dark(true), "same scheme is a no-op");
    assert!(session.take_delta().is_none());

    session.seed_ignore_dark = true;
    assert!(
        !session.set_dark(false),
        "seeded dark ignore suppresses theme toggle"
    );
}

#[test]
fn incremental_delta_omits_unchanged_fields_and_seeded_full_is_larger() {
    let src = r##"
component App
  state count = 0
  action inc
    count = count + 1
  view
    column width="100%" height="100%" background-color="Canvas"
      button press=inc testId="inc-btn"
        text `Count: ${count}` color="CanvasText" testId="count-label"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let _ = session.take_delta().expect("initial whole");
    fn find_pressable(snap: &Snapshot, id: u32) -> Option<(u32, u32)> {
        let item = snap.item(id)?;
        if item.node.flags & flag::PRESSABLE != 0 {
            return Some((id, item.node.generation));
        }
        item.children.iter().find_map(|&c| find_pressable(snap, c))
    }
    let btn = session
        .roots()
        .iter()
        .copied()
        .find_map(|root| find_pressable(session.snapshot(), root))
        .expect("pressable button");
    let rev = session.snapshot().header.revision;
    assert!(session.press(rev, btn.0, btn.1, 10));
    let compact = session.take_delta().expect("compact delta").to_vec();
    assert_eq!(compact[12], 0, "incremental delta");

    session.seed_force_full_delta = true;
    let rev2 = session.snapshot().header.revision;
    assert!(session.press(rev2, btn.0, btn.1, 20));
    let full = session.take_delta().expect("seeded full delta").to_vec();
    assert!(
        compact.len() < full.len(),
        "compact bitmask delta ({}) must be smaller than seeded full delta ({})",
        compact.len(),
        full.len()
    );
}

#[cfg(exact_native)]
#[test]
fn gesture_table_projects_into_hybrid_delta() {
    let src = r##"
component App
  view
    column width="100%" height="100%"
      column width=200 height=80 gesture="swipe(both, knee=64, commit=110)"
        text "Swipe me"
"##;
    let plan = contract::compile(src).unwrap().encode();
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let delta = session.take_delta().expect("initial delta").to_vec();
    let needle = b"swipe(both, knee=64, commit=110)";
    assert!(
        delta.windows(needle.len()).any(|w| w == needle),
        "expected encoded delta to carry Table::Gesture spec"
    );
}

#[cfg(all(exact_native, exact_canvas_images))]
#[test]
fn plant_life_contract_hud_surface_record_and_post_message_round_trip() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(manifest_dir.join("../../apps/plant-life/app.contract"))
        .expect("read apps/plant-life/app.contract");
    let plan = contract::compile(&src)
        .expect("compile plant-life")
        .encode();
    let viewport = Viewport {
        width: 412.0,
        height: 915.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    let _ = session.take_delta().expect("initial plant-life delta");

    // Seeded check: an unknown surface target must not emit HUD state changes.
    let _ = session.set_surface_record("other", r#"{"coins":999}"#);
    assert!(
        session.take_delta().is_none(),
        "unknown surface target must emit no HUD delta"
    );
    assert!(session.take_surface_message().is_none());

    // Push a live HUD JSON snapshot for exactSurface("world") and confirm coins text updates.
    let hud_json = r#"{"coins":77,"heldName":"Tulip","heldCount":3,"water":2,"waterMax":3,"food":1,"foodMax":3,"bag":0,"bagValue":0,"timeLabel":"04:15","sky":"Clear","lookName":"Art pass","overview":false,"closeup":false,"note":"","promptTitle":"Plant Tulip","promptHint":"Tap Act","actLabel":"Act (E)","actReady":true,"waterLabel":"Water (R)","feedLabel":"Feed (F)","harvestLabel":"Harvest All","harvestReady":false,"shop":[],"bagItems":[],"market":[],"garden":[],"restockS":45}"#;
    assert!(session.set_surface_record("world", hud_json));
    let delta = session
        .take_delta()
        .expect("delta after surface record")
        .to_vec();
    assert!(
        delta.windows(b"77c".len()).any(|w| w == b"77c"),
        "expected updated HUD delta to carry 77c from surface record"
    );

    // Press the Overview button (testId="btn-overview") and confirm postMessage("overview", "world").
    let overview_id = session
        .test_ids
        .iter()
        .find_map(|(&id, name)| (name == "btn-overview").then_some(id))
        .expect("btn-overview testId");
    let gen = session
        .snapshot()
        .item(overview_id)
        .unwrap()
        .node
        .generation;
    let rev = session.snapshot().header.revision;
    assert!(session.press(rev, overview_id, gen, 50));
    let msg = session
        .take_surface_message()
        .expect("surface message emitted by btn-overview");
    assert_eq!(msg, ("world".to_string(), "overview".to_string()));
    assert!(session.take_surface_message().is_none());
}
