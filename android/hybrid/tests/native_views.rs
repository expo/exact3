//! Integration, P9 isolation, and P13 fail-closed tests for opt-in Android hybrid native views
//! (`Kind::NativeView`, `Table::NativeViewData`, `EXNV` tail, `ExactNativeViewHostStub` vs
//! `native_views/ExactNativeViewHost`, and conditional ProGuard keep rules, `LLP 1024`).

mod wire;

#[cfg(all(exact_native, exact_native_views))]
mod native_view_tests {
    use exact_android::native_views::{decode_native_view_tail, NATIVE_VIEW_TAIL_MAGIC};
    use exact_android::{FixedMeasure, Session};
    use exact_engine_api::{SafeAreaInsets, Viewport};

    fn viewport() -> Viewport {
        Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        }
    }

    fn compile_native_view_app(tag: &str, source: &str) -> Vec<u8> {
        let dir = std::env::temp_dir().join(format!(
            "exact-android-native-views-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("app.json"),
            r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"},"modules":["map-view"]}"#,
        )
        .unwrap();
        let contract_path = dir.join("app.contract");
        std::fs::write(&contract_path, source).unwrap();
        let plan = contract::compile_path(&contract_path)
            .expect("compile native-view contract")
            .encode();
        let _ = std::fs::remove_dir_all(&dir);
        plan
    }

    const NATIVE_VIEW_APP: &str = r##"
component App
  state city = "sf"
  state lastMsg = ""
  state showMap = true
  action swapCity
    city = "nyc"
  action onChange(next: string)
    lastMsg = next
  action toggleMap
    showMap = !showMap
  view
    column width="100%" height="100%"
      if showMap
        map-view city=city change=onChange width=200 height=120 testId="map"
      text lastMsg
      button press=swapCity
        text "City"
      button press=toggleMap
        text "Toggle"
"##;

    const ALL_EVENTS_APP: &str = r##"
component App
  state log = ""
  action onPress
    log = `${log}[press]`
  action onChange(v: string)
    log = `${log}[change:${v}]`
  action onFocus
    log = `${log}[focus]`
  action onBlur
    log = `${log}[blur]`
  action onKey(k: string)
    log = `${log}[key:${k}]`
  action onHover(over: bool)
    log = `${log}[hover:${over}]`
  action onLoad
    log = `${log}[load]`
  action onMessage(v: string)
    log = `${log}[msg:${v}]`
  action onSubmit
    log = `${log}[submit]`
  view
    column width="100%" height="100%"
      map-view role="button" aria-label="Map" press=onPress change=onChange focus=onFocus blur=onBlur keydown=onKey hover=onHover load=onLoad message=onMessage submit=onSubmit width=200 height=120 testId="map"
      text log
"##;

    fn extract_exnv(delta: &[u8]) -> Option<exact_android::native_views::NativeViewTail> {
        let magic = NATIVE_VIEW_TAIL_MAGIC.to_le_bytes();
        let pos = delta.windows(4).rposition(|w| w == magic)?;
        decode_native_view_tail(&delta[pos..])
    }

    fn find_button(session: &Session, label: &str) -> (u32, u32) {
        for id in session.snapshot().all_reading_order() {
            if let Some(item) = session.snapshot().item(id) {
                for &child in &item.children {
                    if let Some((_, t)) = session.snapshot().row::<exact_scene::Text>(child) {
                        if t == label {
                            return (id, item.node.generation);
                        }
                    }
                }
            }
        }
        panic!("button `{label}` not found");
    }

    #[test]
    fn native_view_emits_exnv_tail_updates_props_handles_message_and_retires_cleanly() {
        let plan_bytes = compile_native_view_app("lifecycle", NATIVE_VIEW_APP);
        let decoded = exact_plan::Plan::decode(&plan_bytes).unwrap();
        assert!(
            exact_core_link::plan_uses_native_views(&decoded),
            "plan with <map-view> must report plan_uses_native_views == true"
        );

        let mut session = Session::boot(
            &plan_bytes,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();

        let d1 = session
            .take_and_acknowledge_delta()
            .expect("initial whole delta");
        let tail1 = extract_exnv(&d1).expect("initial EXNV tail");
        assert!(tail1.whole);
        assert_eq!(tail1.upserts.len(), 1);
        let (nv_id, tag, props) = &tail1.upserts[0];
        assert_eq!(tag, "map-view");
        assert!(props.contains("\"city\":\"sf\""), "props={props}");
        let nv_id = *nv_id;
        let nv_gen = session.snapshot().item(nv_id).unwrap().node.generation;

        // Dispatch a `change` (wire kind 20, ControlChange) native event from the mounted Android view.
        let rev = session.snapshot().header.revision;
        assert!(session.native_event(rev, nv_id, nv_gen, 20, "pin-tapped".into(), 16));
        let d_msg = session
            .take_and_acknowledge_delta()
            .expect("change state update delta");
        assert!(
            d_msg.windows(10).any(|w| w == b"pin-tapped"),
            "native_event change(20) must update bound Contract state"
        );

        // Dynamic prop change emits incremental EXNV upsert.
        let (city_btn, city_gen) = find_button(&session, "City");
        let rev = session.snapshot().header.revision;
        assert!(session.press(rev, city_btn, city_gen, 32));
        let d2 = session
            .take_and_acknowledge_delta()
            .expect("city swap delta");
        let tail2 = extract_exnv(&d2).expect("incremental EXNV prop update");
        assert!(!tail2.whole);
        assert_eq!(tail2.upserts.len(), 1);
        assert_eq!(tail2.upserts[0].0, nv_id);
        assert!(tail2.upserts[0].2.contains("\"city\":\"nyc\""));

        // Unmounting emits incremental EXNV removal.
        let (toggle_btn, toggle_gen) = find_button(&session, "Toggle");
        let rev = session.snapshot().header.revision;
        assert!(session.press(rev, toggle_btn, toggle_gen, 48));
        let d3 = session
            .take_and_acknowledge_delta()
            .expect("unmount native view delta");
        let tail3 = extract_exnv(&d3).expect("incremental EXNV removal");
        assert!(!tail3.whole);
        assert!(tail3.upserts.is_empty());
        assert_eq!(tail3.removals, vec![nv_id]);
    }

    #[test]
    fn all_advertised_native_view_events_deliver_and_stale_generation_is_rejected() {
        let plan_bytes = compile_native_view_app("all-events", ALL_EVENTS_APP);
        let mut session = Session::boot(
            &plan_bytes,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .unwrap();
        let d1 = session.take_and_acknowledge_delta().expect("initial delta");
        let tail1 = extract_exnv(&d1).expect("initial EXNV tail");
        let nv_id = tail1.upserts[0].0;
        let nv_gen = session.snapshot().item(nv_id).unwrap().node.generation;

        // Stale generation negative: must NOT update state.
        let rev0 = session.snapshot().header.revision;
        assert!(
            !session.native_event(rev0, nv_id, nv_gen.wrapping_add(1), 22, "stale".into(), 10),
            "stale generation native_event must be rejected"
        );

        let steps: &[(u32, &str, &str)] = &[
            (0, "", "[press]"),
            (20, "v1", "[change:v1]"),
            (4, "", "[focus]"),
            (5, "", "[blur]"),
            (6, "Enter", "[key:Enter]"),
            (7, "", "[hover:true]"),
            (8, "", "[hover:false]"),
            (21, "", "[load]"),
            (22, "hello", "[msg:hello]"),
            (23, "", "[submit]"),
        ];
        let mut now = 20u64;
        for &(kind, payload, expected) in steps {
            let rev = session.snapshot().header.revision;
            assert!(
                session.native_event(rev, nv_id, nv_gen, kind, payload.into(), now),
                "native_event kind={kind} payload={payload:?} must succeed"
            );
            let delta = session
                .take_and_acknowledge_delta()
                .unwrap_or_else(|| panic!("expected delta for native_event kind={kind}"));
            assert!(
                delta
                    .windows(expected.len())
                    .any(|w| w == expected.as_bytes()),
                "native_event kind={kind} did not land expected token {expected:?}"
            );
            now += 16;
        }
    }

    #[test]
    fn pointer_none_native_view_rejects_input_callbacks_while_allowing_lifecycle_and_exit() {
        const POINTER_NONE_APP: &str = r##"
component App
  state blocked = false
  state log = ""
  action toggleBlock
    blocked = true
  action onPress
    log = `${log}[press]`
  action onChange(v: string)
    log = `${log}[change:${v}]`
  action onLoad
    log = `${log}[load]`
  action onMessage(v: string)
    log = `${log}[msg:${v}]`
  action onSubmit
    log = `${log}[submit]`
  action onBlur
    log = `${log}[blur]`
  action onHover(over: bool)
    if !over
      log = `${log}[leave]`
  action onBtnKey(k: string)
    log = `${log}[key:${k}]`
  view
    column width="100%" height="100%"
      button press=toggleBlock testId="block-btn"
        text "Block"
      map-view role="button" aria-label="Dynamic map" pointer-events=(blocked ? "none" : "auto") press=onPress change=onChange load=onLoad message=onMessage submit=onSubmit blur=onBlur hover=onHover width=200 height=120 testId="dyn-map"
      button pointer-events="none" keydown=onBtnKey testId="kbd-btn"
        text "Kbd"
      text log
"##;
        let plan_bytes = compile_native_view_app("pointer-none", POINTER_NONE_APP);
        let mut session = Session::boot(
            &plan_bytes,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .expect("boot pointer-none native view");
        // Keep d1 InFlight on an unrouted plan!
        let d1 = session.take_delta().expect("initial delta").to_vec();
        let tail = extract_exnv(&d1).expect("EXNV tail");
        let nv_id = tail.upserts[0].0;
        let nv_gen = session.snapshot().item(nv_id).unwrap().node.generation;
        let find_btn = |session: &Session, label: &str| -> (u32, u32) {
            for id in session.snapshot().all_reading_order() {
                if let Some(item) = session.snapshot().item(id) {
                    for &c in &item.children {
                        if session
                            .snapshot()
                            .row::<exact_scene::Text>(c)
                            .is_some_and(|(_, t)| t == label)
                        {
                            return (id, item.node.generation);
                        }
                    }
                }
            }
            panic!("button `{label}` not found");
        };
        let (block_id, block_gen) = find_btn(&session, "Block");
        let (kbd_id, kbd_gen) = find_btn(&session, "Kbd");
        let rev1 = session.snapshot().header.revision;

        // Toggle pointer-events="none" on an UNROUTED plan while d1 is still InFlight:
        // live owner check must drop ControlChange/Activate/Submit BEFORE acknowledgement!
        assert!(session.press(rev1, block_id, block_gen, 8));
        assert!(session.flight_state().is_in_flight());
        for &(kind, payload) in &[(0u32, ""), (20, "late"), (23, "")] {
            let _ = session.native_event(rev1, nv_id, nv_gen, kind, payload.into(), 10);
        }
        assert!(session.acknowledge_in_flight());
        let d2 = session
            .take_and_acknowledge_delta()
            .expect("blocked transition delta");
        for forbidden in ["[press]", "[change:late]", "[submit]"] {
            assert!(
                !d2.windows(forbidden.len())
                    .any(|w| w == forbidden.as_bytes()),
                "in-flight unrouted pointer-events=none must drop {forbidden}"
            );
        }

        // Static blocked state also drops pointer/control callbacks.
        let rev2 = session.snapshot().header.revision;
        for &(kind, payload) in &[(0u32, ""), (20, "x"), (23, "")] {
            let _ = session.native_event(rev2, nv_id, nv_gen, kind, payload.into(), 12);
            assert!(
                session.take_and_acknowledge_delta().is_none(),
                "pointer-events=none native view must drop input callback kind={kind}"
            );
        }

        // Lifecycle (load=21, message=22) AND exit (blur=5, hoverleave=8) callbacks must still deliver!
        for &(kind, payload, expected) in &[
            (21u32, "", "[load]"),
            (22, "ok", "[msg:ok]"),
            (5, "", "[blur]"),
            (8, "", "[leave]"),
        ] {
            let rev = session.snapshot().header.revision;
            assert!(
                session.native_event(rev, nv_id, nv_gen, kind, payload.into(), 20),
                "callback kind={kind} must deliver on pointer-events=none native view"
            );
            let delta = session
                .take_and_acknowledge_delta()
                .expect("expected delta for lifecycle/exit callback");
            assert!(
                delta
                    .windows(expected.len())
                    .any(|w| w == expected.as_bytes()),
                "callback kind={kind} did not land {expected:?}"
            );
        }

        // Non-NativeView controls with pointer-events="none" still receive keyboard events (P11)
        // and ordinary fields must NOT accept NativeEvent::Submit (23) outside Kind::NativeView.
        let rev = session.snapshot().header.revision;
        assert!(session.native_event(rev, kbd_id, kbd_gen, 6, "Enter".into(), 30));
        let delta = session
            .take_and_acknowledge_delta()
            .expect("keyboard event delta on ordinary button");
        assert!(
            delta
                .windows("[key:Enter]".len())
                .any(|w| w == b"[key:Enter]"),
            "ordinary non-NativeView control must keep keyboard delivery under pointer-events=none"
        );
        let rev = session.snapshot().header.revision;
        assert!(
            !session.native_event(rev, kbd_id, kbd_gen, 23, "".into(), 31),
            "NativeEvent::Submit (23) must be scoped strictly to Kind::NativeView"
        );

        // Disabled and inert NativeViews must still deliver exit (Blur=5, HoverLeave=8) and
        // lifecycle (Load=21, Message=22) callbacks so Contract state never strands, while still
        // dropping pointer/control callbacks (press=0, change=20, submit=23).
        const DISABLED_INERT_APP: &str = r##"
component App
  state log = ""
  action onPress
    log = `${log}[press]`
  action onChange(v: string)
    log = `${log}[change:${v}]`
  action onSubmit
    log = `${log}[submit]`
  action onBlur
    log = `${log}[blur]`
  action onHover(over: bool)
    if !over
      log = `${log}[leave]`
  action onLoad
    log = `${log}[load]`
  action onMessage(v: string)
    log = `${log}[msg:${v}]`
  view
    column width="100%" height="100%"
      map-view role="button" aria-label="Disabled map" disabled=true press=onPress change=onChange submit=onSubmit blur=onBlur hover=onHover load=onLoad message=onMessage width=200 height=100
      column inert=true
        map-view role="button" aria-label="Inert map" press=onPress change=onChange submit=onSubmit blur=onBlur hover=onHover load=onLoad message=onMessage width=200 height=100
      text log
"##;
        let di_bytes = compile_native_view_app("disabled-inert", DISABLED_INERT_APP);
        let mut di = Session::boot(
            &di_bytes,
            2,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .expect("boot disabled/inert native views");
        let di_d1 = di.take_and_acknowledge_delta().expect("di initial delta");
        let di_tail = extract_exnv(&di_d1).expect("di EXNV tail");
        assert_eq!(di_tail.upserts.len(), 2);
        for &(id, _, _) in &di_tail.upserts {
            let gen = di.snapshot().item(id).unwrap().node.generation;
            let rev = di.snapshot().header.revision;
            for &(kind, payload) in &[(0u32, ""), (20, "x"), (23, "")] {
                let _ = di.native_event(rev, id, gen, kind, payload.into(), 40);
                assert!(
                    di.take_and_acknowledge_delta().is_none(),
                    "disabled/inert NativeView must drop input callback kind={kind}"
                );
            }
            for &(kind, payload, expected) in &[
                (5u32, "", "[blur]"),
                (8, "", "[leave]"),
                (21, "", "[load]"),
                (22, "ok", "[msg:ok]"),
            ] {
                let rev = di.snapshot().header.revision;
                assert!(
                    di.native_event(rev, id, gen, kind, payload.into(), 50),
                    "disabled/inert NativeView must deliver exit/lifecycle kind={kind}"
                );
                let delta = di
                    .take_and_acknowledge_delta()
                    .expect("expected delta for disabled/inert exit/lifecycle callback");
                assert!(
                    delta
                        .windows(expected.len())
                        .any(|w| w == expected.as_bytes()),
                    "disabled/inert callback kind={kind} did not land {expected:?}"
                );
            }
        }
    }

    #[test]
    fn native_view_inside_dialog_fails_closed_at_admission() {
        const DIALOG_NV_APP: &str = r##"
component App
  view
    main
      dialog id="sheet"
        map-view city="sf" width=200 height=120
"##;
        let plan_bytes = compile_native_view_app("dialog-nv", DIALOG_NV_APP);
        let decoded = exact_plan::Plan::decode(&plan_bytes).unwrap();
        assert!(
            exact_core_link::plan_has_native_view_in_dialog(&decoded),
            "plan_has_native_view_in_dialog must detect native view inside <dialog>"
        );
        let err = Session::boot(
            &plan_bytes,
            1,
            viewport(),
            SafeAreaInsets::default(),
            FixedMeasure,
        )
        .err()
        .expect("native view inside <dialog> must fail closed at boot admission");
        assert!(err.contains("dialog"), "{err}");

        // Nested regions (`dialog -> if -> if -> map-view`), self-popover `map-view`,
        // child component used inside `<dialog>`, and open/dynamic `role` ancestor all fail closed.
        for (name, src) in [
            (
                "nested-regions",
                "component App\n  state a = true\n  state b = true\n  view\n    main\n      dialog id=\"sheet\"\n        if a\n          if b\n            map-view city=\"sf\" width=200 height=120\n",
            ),
            (
                "self-alertdialog",
                "component App\n  view\n    main\n      map-view role=\"alertdialog\" aria-label=\"Map\" city=\"sf\" width=200 height=120\n",
            ),
            (
                "child-component-in-dialog",
                "component App\n  view\n    main\n      dialog id=\"sheet\"\n        MapCard()\ncomponent MapCard\n  view\n    map-view city=\"sf\" width=200 height=120\n",
            ),
            (
                "slot-in-dialog",
                "component App\n  view\n    main\n      DialogShell()\n        map-view city=\"sf\" width=200 height=120\ncomponent DialogShell\n  slot\n  view\n    dialog id=\"sheet\"\n      children\n",
            ),
            (
                "open-role-ancestor",
                "component App\n  state r = \"status\"\n  action edit(v: string)\n    r = v\n  view\n    main\n      input aria-label=\"Role\" value=r input=edit\n      column role=r\n        map-view city=\"sf\" width=200 height=120\n",
            ),
        ] {
            let bytes = compile_native_view_app(name, src);
            let plan = exact_plan::Plan::decode(&bytes).unwrap();
            assert!(
                exact_core_link::plan_has_native_view_in_dialog(&plan),
                "plan_has_native_view_in_dialog must fail closed for {name}"
            );
        }
    }
}

#[test]
fn non_native_view_plan_has_zero_exnv_bytes_and_p9_stub_isolation_holds() {
    let plan = contract::compile("component App\n  view\n    text \"hello\"\n")
        .expect("compile plain contract");
    assert!(
        !exact_core_link::plan_uses_native_views(&plan),
        "non-native-view plan must report plan_uses_native_views == false (P9)"
    );

    let encoded = plan.encode();
    let mut session = exact_android::Session::boot(
        &encoded,
        1,
        exact_engine_api::Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        exact_engine_api::SafeAreaInsets::default(),
        exact_android::FixedMeasure,
    )
    .unwrap();
    let delta = session.take_and_acknowledge_delta().expect("initial delta");
    assert!(
        !delta.windows(4).any(|w| w == 0x4558_4E56u32.to_le_bytes()),
        "non-native-view session must emit 0 EXNV tail bytes (P9)"
    );

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let stub = std::fs::read_to_string(
        root.join("app/src/main/java/exact/android/ExactNativeViewHostStub.kt"),
    )
    .unwrap();
    let real = std::fs::read_to_string(
        root.join("app/src/main/java/exact/android/native_views/ExactNativeViewHost.kt"),
    )
    .unwrap();
    let base_pg = std::fs::read_to_string(root.join("app/proguard-rules.pro")).unwrap();
    let activity_kt =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/ExactActivity.kt"))
            .unwrap();
    let build_sh = std::fs::read_to_string(root.join("build.sh")).unwrap();

    assert!(!stub.contains("JSONObject"));
    assert!(!stub.contains("ExactModule"));
    assert!(!stub.contains("Choreographer"));
    assert!(!base_pg.contains("ExactModule"));
    assert!(!root.join("app/proguard-native-views.pro").exists());
    assert!(real.contains("createExactModule(ctx)"));
    assert!(!real.contains("ExactAppModuleRegistry"));
    assert!(real.contains("upsertCount <= buf.remaining() / 12"));
    assert!(real.contains("Looper.myLooper() != Looper.getMainLooper() || inSync"));
    assert!(
        real.contains("bindings[id] === cur")
            && real.contains("cur.generation == generation")
            && real.contains("WIRE_FOCUS")
            && real.contains("WIRE_BLUR")
            && real.contains("WIRE_KEY")
            && real.contains("WIRE_HOVER_LEAVE")
    );
    assert!(real.contains("fun notifyBackStateChanged()"));
    assert!(real.contains("malformed EXNV props JSON"));
    assert!(real.contains("val isFocusBlocked = isInert || node.isDisabled"));
    assert!(real.contains("val isPointerBlocked = isFocusBlocked || node.isPointerNone"));
    assert!(real.contains("override fun dispatchHoverEvent("));
    assert!(real.contains("MotionEvent.ACTION_HOVER_MOVE"));
    assert!(real.contains("clipR <= clipL || clipB <= clipT"));
    assert!(real.contains("fun cancelActiveInput()"));
    assert!(real.contains("outsideClip(ev.x, ev.y)"));
    assert!(real.contains("val finiteGeom = clipValid && absX.isFinite()"));
    assert!(activity_kt
        .contains("if (isRootedWindow || !isTaskRoot || !moveTaskToBack(false)) finish()"));
    assert!(!real.contains("deliverDeepLink"));
    assert!(!build_sh.contains("r8_pg_args=("));
    assert!(!build_sh.contains("urlSchemes"));
    assert!(!build_sh.contains("ExactAppModuleRegistry"));
    assert!(!build_sh.contains("proguard-native-views.pro"));
    assert!(build_sh.contains("os.path.islink(path)"));
    assert!(build_sh.contains("--has-native-views"));
    assert!(build_sh.contains("--cfg exact_native_views"));
    assert!(build_sh.contains("ExactNativeViewHostStub.kt"));
    assert!(build_sh.contains("native_views/ExactNativeViewHost.kt"));
    assert!(
        !root
            .join("app/src/main/java/exact/android/native_views/ExactAppModuleRegistryStub.kt")
            .exists(),
        "silent ExactAppModuleRegistryStub must not exist (P13)"
    );
}

#[cfg(all(not(exact_core_product), not(exact_native_views)))]
#[test]
fn unlinked_native_view_plan_fails_closed_without_exact_native_views_cfg() {
    let dir = std::env::temp_dir().join(format!(
        "exact-android-native-views-unlinked-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("app.json"),
        r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"},"modules":["map-view"]}"#,
    )
    .unwrap();
    let contract_path = dir.join("app.contract");
    std::fs::write(
        &contract_path,
        "component App\n  view\n    map-view city=\"sf\" width=200 height=120\n",
    )
    .unwrap();
    let plan = contract::compile_path(&contract_path)
        .expect("compile native-view contract")
        .encode();
    let _ = std::fs::remove_dir_all(&dir);

    let err = exact_android::Session::boot(
        &plan,
        1,
        exact_engine_api::Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        exact_engine_api::SafeAreaInsets::default(),
        exact_android::FixedMeasure,
    )
    .err()
    .expect("native-view plan must fail closed without --cfg exact_native_views");
    assert!(
        err.contains("exact_native_views"),
        "expected exact_native_views refusal, got: {err}"
    );
}
