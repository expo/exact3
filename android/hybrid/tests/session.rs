use exact_android::{launch_urls, FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use exact_scene::flag;

const LIST_APP: &str = r##"
type Row = {
  id: string,
  title: string,
}

source fetchRows() -> Row[200]:
  url "http://127.0.0.1:8787/rows"

component App:
  resource rows = fetchRows() as shape Row[200] else empty()
  state taps = 0

  action bump:
    taps = taps + 1

  view:
    column width="100%" height="100%" background-color="#ffffff":
      button press=bump testId="bump-btn":
        text `Taps: ${taps}` testId="tap-count"
      list virtualized=true flex=1 min-height=0 width="100%" estimated-item-height=48 testId="main-list":
        for row in rows key=row.id:
          column width="100%" height=48 padding=8 testId=`row-${row.id}`:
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
        .take_and_acknowledge_delta()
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
        .take_and_acknowledge_delta()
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
    let _ = session.take_and_acknowledge_delta();
    let quiet = session.quiet_interval(list_id);
    assert!(
        quiet.is_some_and(|(lo, hi)| lo < hi),
        "virtualized list exposes non-empty quiet scroll interval: {quiet:?}"
    );

    assert!(session.scroll(list_id, 1200.0, 20));
    let scrolled = session
        .take_and_acknowledge_delta()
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

#[cfg(exact_native)]
#[test]
fn a_box_with_a_press_handler_accepts_input_until_disabled() {
    let plan = compile_plan(
        r#"
component App
  state saved = false
  action save
    saved = true
  view
    column
      box role="button" press=save disabled=saved
        text "Save"
      box role="button"
        text "Label"
      text (saved ? "Done" : "Pending")
"#,
    );
    let viewport = Viewport {
        width: 390.0,
        height: 844.0,
        font: 16.0,
    };
    let mut session =
        Session::boot(&plan, 1, viewport, SafeAreaInsets::default(), FixedMeasure).unwrap();
    session.take_and_acknowledge_delta().unwrap();
    let parent = |label| {
        let text = find_text_node(&session, label).unwrap();
        session.snapshot().parent(text).unwrap()
    };
    let save = parent("Save");
    let label = parent("Label");
    assert_eq!(
        session.snapshot().tier(save, exact_scene::Host::Uikit),
        Some(exact_scene::Tier::View)
    );
    let press = |session: &mut Session, id, now| {
        let snapshot = session.snapshot();
        session.press(
            snapshot.header.revision,
            id,
            snapshot.item(id).unwrap().node.generation,
            now,
        )
    };
    assert!(!press(&mut session, label, 1));
    assert!(press(&mut session, save, 2));
    session.take_and_acknowledge_delta().unwrap();
    assert!(find_text_node(&session, "Done").is_some());
    assert!(!press(&mut session, save, 3));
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
        .take_and_acknowledge_delta()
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
    let modal_delta = session
        .take_and_acknowledge_delta()
        .expect("modal push delta")
        .to_vec();
    assert_eq!(modal_delta[12], 0, "modal push publishes incremental delta");
    assert!(
        find_text_node(&session, "Compose Modal").is_some(),
        "modal route mounts"
    );

    // Back dismisses the modal back to Notes Home.
    assert!(session.back(20), "back failed: {:?}", session.last_error());
    let back_delta = session
        .take_and_acknowledge_delta()
        .expect("modal back delta")
        .to_vec();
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
    let detail_delta = session
        .take_and_acknowledge_delta()
        .expect("detail push delta")
        .to_vec();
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
    let _ = session.take_and_acknowledge_delta().expect("reset delta");
    assert!(
        find_text_node(&session, "Note 7").is_none(),
        "reset removes detail route"
    );
    assert!(
        find_text_node(&session, "Notes Home").is_some(),
        "reset restores home route"
    );
}

#[test]
fn hybrid_build_script_handles_relative_out_paths_and_isolates_rustflags() {
    use std::process::Command;

    let script = include_str!("../build.sh");
    // 1. Verify relative --out canonicalization via real /bin/sh (including spaces and symlinks).
    let canon_snippet = script
        .lines()
        .skip_while(|l| !l.starts_with("out_dir=$(dirname"))
        .take(5)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        canon_snippet.contains("cd -P --"),
        "expected physical canonicalization in build.sh:\n{canon_snippet}"
    );
    let tmp = std::env::temp_dir().join(format!("exact-hybrid-out-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let spaced = tmp.join("work dir");
    std::fs::create_dir_all(&spaced).unwrap();
    let probe = format!(
        "set -eu\nroot={:?}\nout_apk=\"rel/sub/app.apk\"\n{canon_snippet}\nmkdir -p \"$stage/classes\"\nprintf x > \"$stage/classes/A.class\"\n(cd \"$stage/classes\" && zip -q -r \"$stage/app-classes.jar\" .)\ntest -f \"$stage/app-classes.jar\"\nprintf '%s' \"$out_apk\"\nrm -rf \"$stage\"\n",
        tmp.to_str().unwrap()
    );
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(&probe)
        .current_dir(&spaced)
        .output()
        .expect("run /bin/sh relative --out check");
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        out.status.success(),
        "relative --out staging failed in spaced cwd: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let resolved = String::from_utf8_lossy(&out.stdout);
    assert!(
        resolved.starts_with('/') && resolved.ends_with("/work dir/rel/sub/app.apk"),
        "expected absolute canonical out_apk, got: {resolved}"
    );

    // 2. Verify every run_locked_cdylib_build block in build.sh runs in a subshell so exported
    //    Android RUSTFLAGS do not leak into subsequent host cargo invocations under POSIX /bin/sh.
    let lines: Vec<&str> = script.lines().collect();
    let mut blocks = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("run_locked_cdylib_build ") {
            blocks += 1;
            let open = (0..idx)
                .rev()
                .find(|&i| lines[i].trim() == "(")
                .expect("run_locked_cdylib_build must sit inside a (...) subshell");
            let close = (idx + 1..lines.len())
                .find(|&i| lines[i].trim() == ")")
                .expect("subshell around run_locked_cdylib_build must close");
            let body: String = lines[open..=close]
                .iter()
                .map(|l| {
                    if l.trim().starts_with("run_locked_cdylib_build ") {
                        "        run_locked_cdylib_build"
                    } else if l.trim().starts_with("cargo build")
                        || l.trim().starts_with("--")
                        || l.trim().starts_with("-p ")
                        || l.trim().starts_with("-Z ")
                    {
                        ""
                    } else {
                        *l
                    }
                })
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            let leak_probe = format!(
                "set -eu\nroot=/tmp\npkg=org.exact.app\nclang=fake-clang\nrustflags='-C link-arg=-Wl,--gc-sections'\nrun_locked_cdylib_build() {{ :; }}\n{body}\nprintf '%s' \"${{RUSTFLAGS:-}}\"\n"
            );
            let out = Command::new("/bin/sh")
                .env_remove("RUSTFLAGS")
                .arg("-c")
                .arg(&leak_probe)
                .output()
                .expect("run /bin/sh RUSTFLAGS leak probe");
            assert!(
                out.status.success(),
                "leak probe failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                out.stdout.is_empty(),
                "Android RUSTFLAGS leaked out of subshell block #{blocks}: {:?}",
                String::from_utf8_lossy(&out.stdout)
            );
            // W1 seeded check: removing the subshell parens leaks RUSTFLAGS into the parent shell.
            let unisolated: String = body
                .lines()
                .filter(|l| {
                    let t = l.trim();
                    t != "(" && t != ")"
                })
                .collect::<Vec<_>>()
                .join("\n");
            let seeded = format!(
                "set -eu\nroot=/tmp\npkg=org.exact.app\nclang=fake-clang\nrustflags='-C link-arg=-Wl,--gc-sections'\nrun_locked_cdylib_build() {{ :; }}\n{unisolated}\nprintf '%s' \"${{RUSTFLAGS:-}}\"\n"
            );
            let seeded_out = Command::new("/bin/sh")
                .env_remove("RUSTFLAGS")
                .arg("-c")
                .arg(&seeded)
                .output()
                .expect("run seeded leak probe");
            assert!(
                !seeded_out.stdout.is_empty(),
                "seeded unisolated export must visibly leak RUSTFLAGS"
            );
        }
    }
    assert_eq!(
        blocks, 3,
        "expected 3 isolated run_locked_cdylib_build subshell blocks in android/hybrid/build.sh"
    );
}
