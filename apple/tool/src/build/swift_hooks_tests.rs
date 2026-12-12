use super::{DeliveryHooks, SwiftHooks, DELIVERY_HOOKS, ORIGIN_DELIVERY_HOOKS};

fn keeps(hooks: SwiftHooks) -> bool {
    let mut out = String::new();
    hooks.emit_host_hooks(&mut out);
    out.contains("exact_session_keep_turns(session)")
}

#[test]
fn a_resident_session_is_not_asked_to_keep_turn_records() {
    let created = |resident| super::create_app_session("create", "measure", resident);
    assert!(created(false).contains("keepTurnRecords(made)"));
    assert!(!created(true).contains("keepTurnRecords"));
}

#[test]
fn a_label_defers_only_to_the_controls_a_product_selects() {
    let hook = |hooks: SwiftHooks| {
        let mut out = String::new();
        hooks.emit_host_hooks(&mut out);
        out.lines()
            .find(|line| line.contains("func drawsItsOwnText"))
            .map(str::to_owned)
    };
    let typography = || SwiftHooks {
        typography: true,
        ..SwiftHooks::default()
    };
    assert_eq!(hook(typography()), None);
    assert_eq!(
        hook(SwiftHooks {
            button: true,
            ..SwiftHooks::default()
        }),
        None
    );
    let button = hook(SwiftHooks {
        button: true,
        ..typography()
    })
    .unwrap();
    assert!(button.contains("view is UIButton") && !button.contains("UITextField"));
    let both = hook(SwiftHooks {
        button: true,
        field: true,
        ..typography()
    })
    .unwrap();
    assert!(both.contains("view is UIButton || view is UITextField"));
    let select_only = hook(SwiftHooks {
        select_control: true,
        ..typography()
    })
    .unwrap();
    assert!(select_only.contains("view is UIButton") && !select_only.contains("UITextField"));

    let mut shown_select = String::new();
    SwiftHooks {
        select_control: true,
        captured_shown: true,
        ..SwiftHooks::default()
    }
    .emit_host_hooks(&mut shown_select);
    assert!(
        shown_select.contains("guard let shown = snapshot.shown(target) else"),
        "deliverSelectValue unwraps snapshot first and must not optional-chain snapshot?.shown"
    );
    assert!(!shown_select.contains("snapshot?.shown(target)"));
}

#[test]
fn only_a_product_with_a_drive_caller_keeps_turn_records() {
    let default = SwiftHooks::default;
    assert!(!keeps(default()));
    assert!(keeps(SwiftHooks {
        development: true,
        ..default()
    }));
    assert!(keeps(SwiftHooks {
        list_acceptance: true,
        ..default()
    }));
}

#[test]
fn row_recycle_hooks_are_void_without_lists_and_stub_only_unselected_features() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(plain.contains("typealias RowRecyclePlan = Void"));
    assert!(plain.contains("func prepareRowRecycle("));
    assert!(!plain.contains("func rowRecycleShapeFlags("));

    let mut list = String::new();
    SwiftHooks {
        row_recycle: true,
        images: true,
        hover: true,
        ..SwiftHooks::default()
    }
    .emit(&mut list);
    assert!(!list.contains("typealias RowRecyclePlan = Void"));
    assert!(list.contains("SceneFlag.nativeHover"));
    assert!(!list.contains("func resetRecycledImage("));
    assert!(!list.contains("func resetRecycledHover("));
    assert!(!list.contains("func resetRecycledLabel("));
    assert!(!list.contains("func clearAttributedForTypography("));
    assert!(!list.contains("Field("), "a field row is never paired");
    assert!(!list.contains("clearImageLoadFailure"));

    let mut list_typo = String::new();
    SwiftHooks {
        row_recycle: true,
        typography: true,
        ..SwiftHooks::default()
    }
    .emit(&mut list_typo);
    assert!(list_typo.contains(
        "func clearAttributedForTypography(_ view: SessionView, _ label: UILabel) { view.clearAttributedWithoutKernScan(label) }"
    ));
    assert!(list_typo.contains(
        "func resetRecycledLabel(_ view: SessionView, _ child: UIView) { view.resetRecycledTypography(child) }"
    ));
}

#[test]
fn ibex_carrier_hooks_are_empty_stubs_until_opted_in() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(plain.contains("@inline(__always) func prepareIbexCarrier() -> AnyObject? { nil }"));
    assert!(!plain.contains("IbexCarrierHost"));
    assert!(!plain.contains("installIbexCarrier"));
    assert!(!plain.contains("pumpIbexCarrier"));

    let mut wired = String::new();
    SwiftHooks {
        ibex_carrier: true,
        ..SwiftHooks::default()
    }
    .emit(&mut wired);
    assert!(wired.contains("IbexCarrierHost.loadBundled(plan: $0)"));
    assert!(!wired.contains("DeliveryHost"));
    assert!(wired.contains("(carrier as? IbexCarrierHost)?.close()"));
    assert!(wired.contains("func installIbexCarrier("));
    assert!(wired.contains("func pumpIbexCarrier("));
    assert!(wired.contains("func closeIbexCarrierHost("));

    // Archive recipe selection enables `--features ibex-carrier` (or `exact-apple-session/ibex-carrier`)
    // cleanly on its own and combined with `gestures`, keeping default catalogues untouched (P9).
    let (pkg, lib, args) = super::optional_feature_archive_args(
        "aarch64-apple-ios-sim",
        "rust-native",
        "session",
        false,
        true,
    );
    assert_eq!(pkg, "exact-apple-session");
    assert_eq!(lib, "exact_apple_session");
    assert!(args
        .windows(2)
        .any(|w| w[0] == "--features" && w[1] == "ibex-carrier"));
    assert!(args
        .windows(2)
        .any(|w| w[0] == "--target-dir" && w[1] == "target/skelios/rust-native-ibex"));

    let (pkg_in, lib_in, args_both) = super::optional_feature_archive_args(
        "aarch64-apple-ios-sim",
        "rust-native",
        "inputs",
        true,
        true,
    );
    assert_eq!(pkg_in, "exact-apple-inputs");
    assert_eq!(lib_in, "exact_apple_inputs");
    assert!(args_both.windows(2).any(|w| w[0] == "--features"
        && w[1] == "exact-apple-session/gestures,exact-apple-session/ibex-carrier"));
    assert!(args_both
        .windows(2)
        .any(|w| w[0] == "--target-dir" && w[1] == "target/skelios/rust-native-gestures-ibex"));

    // `image_reports` forwards `gestures`/`ibex-carrier` as top-level package features (not `exact-apple-session/*`).
    let (pkg_ir, lib_ir, args_ir) = super::optional_feature_archive_args(
        "aarch64-apple-ios-sim",
        "rust-native",
        "image_reports",
        true,
        true,
    );
    assert_eq!(pkg_ir, "exact-apple-image-reports");
    assert_eq!(lib_ir, "exact_apple_image_reports");
    assert!(args_ir
        .windows(2)
        .any(|w| w[0] == "--features" && w[1] == "gestures,ibex-carrier"));

    // Gesture C header must match Rust's 5-parameter `exact_gesture_reorder_step_scroll`
    // and visitor-based `exact_gesture_reorder_sync_snapshot`.
    assert!(super::GESTURE_BRIDGE_C_HEADER.contains(
        "bool exact_gesture_reorder_step_scroll(void *, uint64_t, double, double, double);"
    ));
    assert!(super::GESTURE_BRIDGE_C_HEADER
        .contains("typedef void (*ExactReorderVisit)(const void *, void *, ExactReorderRowEmit);"));
    assert!(super::GESTURE_BRIDGE_C_HEADER.contains(
        "bool exact_gesture_reorder_sync_snapshot(void *, const void *, ExactReorderVisit, double, void *, ExactReorderListQuery, ExactReorderHandleEmit);"
    ));
    let (image_header, image_swift) = crate::build::images::image_api().unwrap();
    assert!(image_header.contains(
        "void exact_images_snapshot_visit_reorders(const void *, void *, ExactReorderRowEmit);"
    ));
    assert!(image_swift
        .contains("let exact_snapshot_visit_reorders = exact_images_snapshot_visit_reorders"));

    let mut delivered = String::new();
    SwiftHooks {
        ibex_carrier: true,
        delivery: DeliveryHooks::View,
        ..SwiftHooks::default()
    }
    .emit(&mut delivered);
    assert!(delivered.contains(
        "DeliveryHost.loadPlanAndAsset(attachedTo: view, planName: \"hello.plan\", assetName: \"app.ibc\")"
    ));
    assert!(delivered.contains("host.onDemoted"));
    assert!(delivered.contains("carrier.reload(plan: p, ibc: b)"));

    let mut origin_delivered = String::new();
    SwiftHooks {
        ibex_carrier: true,
        delivery: DeliveryHooks::Origin,
        ..SwiftHooks::default()
    }
    .emit(&mut origin_delivered);
    assert!(origin_delivered.contains("planName: \"origin.plan\", assetName: \"app.ibc\""));
}

#[test]
fn delivery_hooks_are_emitted_only_when_opted_in() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(
        !plain.contains("Delivery"),
        "an app without delivery.json names no hook"
    );

    let mut wired = String::new();
    SwiftHooks {
        delivery: DeliveryHooks::View,
        ..SwiftHooks::default()
    }
    .emit(&mut wired);
    assert_eq!(wired.matches(DELIVERY_HOOKS).count(), 1);
    assert!(
        !DELIVERY_HOOKS.contains("try"),
        "a refused launch must fall back, not throw"
    );
    assert!(!wired.contains("OriginStartup"));

    let mut origin = String::new();
    SwiftHooks {
        delivery: DeliveryHooks::Origin,
        ..SwiftHooks::default()
    }
    .emit(&mut origin);
    assert_eq!(origin.matches(ORIGIN_DELIVERY_HOOKS).count(), 1);
    assert!(origin.contains("DeliveryHost.originPlanPath(attachedTo: startup)"));
    assert!(origin.contains("DeliveryHost.transfer(from: startup, to: view)"));
}

/// The origin start reads the delivered envelope, so the plan is resolved before
/// `exact_origin_begin`, and the host reaches the mounted view before it opens.
#[test]
fn origin_startup_resolves_delivery_before_its_start_and_hands_the_host_to_its_view() {
    let source = include_str!("../../../swift/OriginStartup.swift");
    let at = |needle: &str| {
        source
            .find(needle)
            .unwrap_or_else(|| panic!("OriginStartup.swift names {needle}"))
    };
    assert!(at("originDeliveryPlan(self)") < at("start = exact_origin_begin("));
    assert!(at("transferOriginDelivery(self, to: host)") < at("host.open(\"exact3:///\""));
    assert!(at("closeOriginDelivery(self)") > at("func sceneDidDisconnect"));
}

#[test]
fn gesture_bridge_hooks_are_empty_stubs_until_opted_in() {
    let mut plain = String::new();
    SwiftHooks {
        appearance: true,
        ..SwiftHooks::default()
    }
    .emit(&mut plain);
    assert!(
        plain.contains("@inline(__always) func hasGestureBridge(_ view: UIView) -> Bool { false }")
    );
    assert!(plain.contains("@inline(__always) func attachGestureBridge("));
    assert!(plain.contains("@inline(__always) func gestureFace(_ id: UInt32) {}"));
    assert!(plain.contains("@inline(__always) func resetRecycledGesture(_ view: UIView) {}"));
    assert!(plain.contains("@inline(__always) func syncGestureBridge("));
    assert!(plain.contains("@inline(__always) func detachAllGestureBridges() {}"));
    assert!(!plain.contains("ExactGestureBridge"));

    let mut wired = String::new();
    SwiftHooks {
        appearance: true,
        gestures: true,
        ..SwiftHooks::default()
    }
    .emit(&mut wired);
    assert!(wired.contains("ExactGestureBridge(nodeId: nodeId, dsl: dsl)"));
    assert!(wired.contains("func hasGestureBridge(_ view: UIView) -> Bool { view.gestureRecognizers?.contains(where: { $0 is ExactGestureBridge || $0 is ExactReorderRecognizer }) == true }"));
    assert!(wired.contains("ExactSceneGesture?"));
    assert!(wired.contains("SceneTable.gesture.rawValue"));
    assert!(wired.contains(
        "ExactGestureBridge.sync(view, in: self, nodeId: UInt64(id), dsl: dsl, paintLayer: layers[id])"
    ));
    assert!(wired.contains("ExactGestureBridge.closeSession(self)"));
    assert!(wired.contains("ExactGestureBridge.detach(view)"));
    assert!(wired.contains("(bridge as? ExactGestureBridge)?.close()"));
    assert!(super::GESTURE_BRIDGE_C_HEADER.contains("exact_gesture_sample_transform"));
    assert!(super::GESTURE_BRIDGE_C_HEADER.contains("exact_gesture_handoff_bounds"));
    assert_eq!(
        super::scene_catalogue(false, false, true, true, false),
        "rust-native"
    );
    assert_eq!(
        super::scene_catalogue(true, false, true, true, true),
        "rust-vectors-native-images"
    );
}

#[test]
fn tier2_hooks_keep_standalone_glyph_text_interactive_and_control_labels_non_interactive() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(
        plain.contains(
            "@inline(__always) func isNonInteractiveTextView(_ view: UIView) -> Bool { view is UILabel }"
        ),
        "{plain}"
    );

    let mut tier2 = String::new();
    SwiftHooks {
        tier2_text: true,
        ..SwiftHooks::default()
    }
    .emit(&mut tier2);
    assert!(tier2.contains("guard view is GlyphTextView else { return false }"));
    assert!(tier2.contains("if ancestor is UIControl { return true }"));
    assert!(tier2.contains("if ancestor === self { return false }"));
    assert!(!tier2.contains("view is UILabel || view is GlyphTextView"));
}

#[test]
fn sdui_hooks_are_void_without_surfaces_and_bind_session_bridge_when_selected() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(plain.contains("typealias ExactSduiHostRef = Void"));
    assert!(plain.contains("func hasSduiBridge() -> Bool { false }"));
    assert!(plain.contains("func attachSduiBridgeIfSelected("));
    assert!(!plain.contains("ExactSduiSessionBridge"));

    let mut enabled = String::new();
    SwiftHooks {
        sdui: true,
        ..SwiftHooks::default()
    }
    .emit(&mut enabled);
    assert!(enabled.contains("typealias ExactSduiHostRef = ExactSduiSessionBridge"));
    assert!(enabled.contains("ExactSduiSessionBridge(sessionId: sessionId"));
    assert!(enabled.contains("viewportHeight: bounds.height"));
    assert!(enabled.contains("func hasSduiBridge() -> Bool { true }"));
}

#[test]
fn fold_env_hooks_are_absent_by_default_and_emitted_when_selected_1245() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(
        !plain.contains("FoldHost"),
        "P9: default Links.swift must not mention FoldHost"
    );
    assert!(!plain.contains("sendViewportSample"));
    assert!(!plain.contains("prepareFoldHost"));
    assert!(!plain.contains("closeFoldHost"));

    let mut wired = String::new();
    SwiftHooks {
        viewport: true,
        fold_env: true,
        ..SwiftHooks::default()
    }
    .emit(&mut wired);
    assert!(
        wired.contains("func prepareFoldHost(_ view: SessionView) { FoldHost.ensure(on: view) }")
    );
    assert!(wired.contains("func foldSampleNeedsReport(_ view: SessionView) -> Bool"));
    assert!(wired.contains("func sendViewportSample(_ view: SessionView"));
    assert!(wired.contains("func engineSplitColumnFrames(_ view: SessionView"));
    assert!(
        wired.contains("func closeFoldHost(_ view: SessionView) { FoldHost.detach(from: view) }")
    );
}

#[test]
fn fold_env_selection_omits_hello_and_selects_fold_regions_and_splits_1245() {
    let hello = contract::compile_path(&crate::root().join("apps/hello/app.contract")).unwrap();
    assert!(
        !crate::selection::fold_env(&hello),
        "P9: apps/hello must never select FoldHost.swift"
    );

    let notes = contract::compile_path(&crate::root().join("apps/notes/app.contract")).unwrap();
    assert!(
        !crate::selection::fold_env(&notes),
        "P9: apps/notes must not select FoldHost.swift"
    );

    let segments = contract::compile(include_str!(
        "../../../../contract/corpus/segments.contract"
    ))
    .unwrap();
    assert!(crate::selection::fold_env(&segments));

    let regions_only = contract::compile(
        "component App\n  view\n    view padding-top=\"env(-exact-layout-margins-inset-top)\"\n      text \"Hi\"\n",
    )
    .unwrap();
    assert!(crate::selection::fold_env(&regions_only));

    let segment_style_only = contract::compile(
        "component App\n  view\n    view width=\"env(viewport-segment-width 0 0)\"\n      text \"Hi\"\n",
    )
    .unwrap();
    assert!(crate::selection::fold_env(&segment_style_only));

    let split_plan = contract::compile(
        "routes nav\n  inbox \"/\" split Inbox width=240 minWidth=600 empty=Empty\n    item \"/item/:id: uint\" Item\n  notfound NotFound\ncomponent App\n  view\n    main\n      outlet\ncomponent Inbox\n  view\n    text \"Inbox\"\ncomponent Empty\n  view\n    text \"Empty\"\ncomponent Item\n  props\n    id: number\n  view\n    text `${id}`\ncomponent NotFound\n  props\n    url: string\n  view\n    text url\n",
    )
    .unwrap();
    assert!(crate::selection::fold_env(&split_plan));

    let plain_viewport_pointer = contract::compile(
        "type Viewport = {\n  pointer: string,\n}\ncomponent App:\n  resource vp = exactViewport() as shape Viewport\n  view:\n    text vp.pointer\n",
    )
    .unwrap();
    assert!(!crate::selection::fold_env(&plain_viewport_pointer));
}

#[test]
fn textarea_hooks_are_absent_by_default_and_selected_only_for_textarea_plans_1245_s2() {
    let mut plain = String::new();
    SwiftHooks {
        field: true,
        typography: true,
        ..SwiftHooks::default()
    }
    .emit(&mut plain);
    assert!(
        !plain.contains("SceneTextArea"),
        "P9: field-only Links.swift must not mention SceneTextArea"
    );
    assert!(!plain.contains("textAreaViewType"));
    assert!(!plain.contains("UITextView"));

    let mut wired = String::new();
    SwiftHooks {
        field: true,
        textarea: true,
        typography: true,
        native_hints: true,
        text_styles: true,
        ..SwiftHooks::default()
    }
    .emit(&mut wired);
    assert!(wired.contains(
        "func textAreaViewType(_ view: SessionView) -> UIView.Type? { SceneTextArea.self }"
    ));
    assert!(wired.contains("func installTextAreaView(_ view: SessionView"));
    assert!(wired.contains("func retireTextArea(_ view: SessionView"));
    assert!(wired.contains("func disposeTextArea(_ view: SessionView"));
    assert!(wired.contains("func applyTextAreaGate(_ view: SessionView"));
    assert!(wired.contains("func applyTextInputHints(_ id: UInt32"));
    assert!(wired.contains("func textInputAlignmentFor(_ id: UInt32"));
    assert!(wired.contains("func applyTextInputDirection(_ id: UInt32"));
    assert!(wired.contains("view is UITextView"));

    // P9: apps/hello, apps/shop, apps/caltrain, and apps/notes (input-only) must NOT select TextArea.swift.
    for app in ["hello", "shop", "caltrain", "notes"] {
        let plan = contract::compile_path(&crate::root().join(format!("apps/{app}/app.contract")))
            .unwrap();
        assert!(
            !crate::selection::textarea(&plan),
            "P9: apps/{app} must not select TextArea.swift (0 B)"
        );
    }

    // A plan declaring `textarea` MUST select TextArea.swift.
    let multiline = contract::compile(
        "component App\n  state body = \"\"\n  action edit(v: string)\n    body = v\n  view\n    textarea value=body input=edit aria-label=\"Body\"\n",
    )
    .unwrap();
    assert!(crate::selection::textarea(&multiline));
    assert!(crate::selection::native(&multiline, "Field"));

    // Single-line `input` must NOT select TextArea.swift.
    let single = contract::compile(
        "component App\n  state title = \"\"\n  action edit(v: string)\n    title = v\n  view\n    input value=title input=edit aria-label=\"Title\"\n",
    )
    .unwrap();
    assert!(!crate::selection::textarea(&single));
    assert!(crate::selection::native(&single, "Field"));
}

#[test]
fn modal_sheet_layout_hook_is_emitted_only_for_sheet_products() {
    let push_only = contract::compile(
        "routes nav\n  home \"/\" Home\n    detail \"/detail\" Detail\n  notfound NotFound\ncomponent App\n  view\n    column\n      outlet\ncomponent Home\n  view\n    text \"Home\"\ncomponent Detail\n  view\n    text \"Detail\"\ncomponent NotFound\n  view\n    text \"404\"\n",
    )
    .unwrap();
    let mut push_hooks = SwiftHooks::default();
    push_hooks.configure_window_hosts(&push_only, true, false, false, false, false);
    assert!(!push_hooks.modal_sheets);
    let mut push_out = String::new();
    push_hooks.emit(&mut push_out);
    assert!(!push_out.contains("func sceneContentDidLayoutHook("));
    assert!(!push_out.contains("func scheduleModalBoundsSyncHook("));

    let with_sheet = contract::compile(
        "routes nav\n  home \"/\" Home\n    edit \"/edit\" modal Edit\n  notfound NotFound\ncomponent App\n  view\n    column\n      outlet\ncomponent Home\n  view\n    text \"Home\"\ncomponent Edit\n  view\n    text \"Edit\"\ncomponent NotFound\n  view\n    text \"404\"\n",
    )
    .unwrap();
    let mut sheet_hooks = SwiftHooks::default();
    sheet_hooks.configure_window_hosts(&with_sheet, true, false, false, false, false);
    assert!(sheet_hooks.modal_sheets);
    let mut sheet_out = String::new();
    sheet_hooks.emit(&mut sheet_out);
    assert!(sheet_out
        .contains("func sceneContentDidLayoutHook(_ view: SessionView, _ content: UIView)"));
    assert!(sheet_out.contains("func scheduleModalBoundsSyncHook(_ view: SessionView)"));
}

#[test]
fn scroll_image_rebalance_hook_emits_for_images_and_appearance_only() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(!plain.contains("func notifyScrollRebalanceImages("));

    let mut images_only = String::new();
    SwiftHooks {
        images: true,
        appearance: true,
        ..SwiftHooks::default()
    }
    .emit(&mut images_only);
    assert!(images_only.contains(
        "@MainActor @inline(__always) func notifyScrollRebalanceImages(_ view: SessionView) { view.scheduleImagePriorityRebalance() }"
    ));
}

#[test]
fn content_owner_links_follow_keyboard_policy_and_local_reads() {
    let routed = contract::compile(
        r#"
routes nav
  home "/"
component App
  action goBack
    nav = back(nav)
  view
    main navigationKey=`${top(nav).id}` navigationBack="goBack" interactive-widget="resizes-visual"
      text "Title"
"#,
    )
    .unwrap();
    let policy = super::owner_policy(&routed);
    assert!(policy.routed && policy.enabled && policy.keep_height);
    let label = contract::compile(
        r#"
component App
  view
    text "var(--exact-safe-area-inset-top)"
"#,
    )
    .unwrap();
    assert!(!super::owner_policy(&label).enabled);
    for (attribute, enabled, keeps) in [
        ("", false, false),
        ("interactive-widget=\"resizes-content\"", true, false),
        ("interactive-widget=\"resizes-visual\"", true, true),
        ("interactive-widget=\"overlays-content\"", true, true),
        (
            "padding-top=\"var(--exact-safe-area-inset-top)\"",
            true,
            false,
        ),
    ] {
        let plan = contract::compile(&format!(
            "component App\n  view\n    main {attribute}\n      text \"Test\"\n"
        ))
        .unwrap();
        let mut out = String::new();
        SwiftHooks {
            owner: super::owner_policy(&plan),
            window_host: true,
            scroll: true,
            ..Default::default()
        }
        .emit(&mut out);
        assert_eq!(out.contains("scheduleOwnerReport"), enabled, "{attribute}");
        assert_eq!(
            out.contains("exact_session_scroll_terms"),
            enabled,
            "{attribute}"
        );
        assert_eq!(out.contains("keepsViewportHeight"), keeps, "{attribute}");
    }
}

#[test]
fn keyboard_host_hooks_are_absent_by_default_and_emitted_only_by_use() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(
        !plain.contains("KeyboardHost"),
        "P9: default Links.swift must not mention KeyboardHost"
    );
    assert!(!plain.contains("func prepareKeyboardHost("));
    assert!(!plain.contains("func recordKeyboardLayout("));
    assert!(!plain.contains("func observedKeyboardOverlap("));

    for hooks in [
        SwiftHooks {
            field: true,
            ..SwiftHooks::default()
        },
        SwiftHooks {
            fold_env: true,
            ..SwiftHooks::default()
        },
        SwiftHooks {
            native_views: true,
            ..SwiftHooks::default()
        },
    ] {
        let mut wired = String::new();
        hooks.emit(&mut wired);
        assert!(wired.contains("func prepareKeyboardHost(_ screen: ScreenController)"));
        assert!(wired.contains(
            "func recordKeyboardLayout(_ screen: ScreenController, _ base: CGRect, _ minY: CGFloat?)"
        ));
        assert!(wired.contains("func observedKeyboardOverlap(_ host: UIView) -> CGRect?"));
    }
}

#[test]
fn image_load_hooks_are_emitted_only_for_images_binding_load_handler() {
    // P9: apps with images (or iframe load=) that do NOT bind load= on <image> stay at 0 B.
    let plain_image = contract::compile(
        "component App\n  view\n    column\n      image \"symbol:star\" aria-label=\"Star\"\n",
    )
    .unwrap();
    assert!(!crate::build::plan_uses_image_load(&plain_image));

    let iframe_load = contract::compile(
        "component App\n  state ok = false\n  action loaded\n    ok = true\n  view\n    column\n      iframe src=\"/deck\" load=loaded\n      image \"symbol:star\" aria-label=\"Star\"\n",
    )
    .unwrap();
    assert!(!crate::build::plan_uses_image_load(&iframe_load));

    for app in ["hello", "caltrain"] {
        let plan = contract::compile_path(&crate::root().join(format!("apps/{app}/app.contract")))
            .unwrap();
        assert!(
            !crate::build::plan_uses_image_load(&plan),
            "P9: apps/{app} must not select ImageLoad.swift"
        );
    }

    let image_with_load = contract::compile(
        "component App\n  state shown = false\n  action onLoaded\n    shown = true\n  view\n    column\n      image \"symbol:star\" load=onLoaded aria-label=\"Star\"\n      text (shown ? \"loaded\" : \"pending\")\n",
    )
    .unwrap();
    assert!(crate::build::plan_uses_image_load(&image_with_load));

    let mut plain_links = String::new();
    SwiftHooks {
        images: true,
        ..SwiftHooks::default()
    }
    .emit(&mut plain_links);
    assert!(!plain_links.contains("ImageLoadHost"));
    assert!(!plain_links.contains("notifyImageLoadedHook"));
    assert!(!plain_links.contains("syncImageLoadSourceHook"));
    assert!(!plain_links.contains("resetImageLoadHook"));
    assert!(!plain_links.contains("resumeImageLoadHost"));
    assert!(!plain_links.contains("closeImageLoadHost"));

    let mut wired_links = String::new();
    SwiftHooks {
        images: true,
        image_load: true,
        ..SwiftHooks::default()
    }
    .emit(&mut wired_links);
    assert!(wired_links.contains("func syncImageLoadSourceHook("));
    assert!(wired_links.contains("func notifyImageLoadedHook("));
    assert!(wired_links.contains("func resetImageLoadHook("));
    assert!(wired_links.contains("func resumeImageLoadHost("));
    assert!(wired_links.contains("func closeImageLoadHost("));
    assert!(wired_links.contains("ImageLoadHost.notifyLoaded("));
}

#[test]
fn fit_sheet_keeps_owner_and_refreshes_its_measurement_only_on_selected_routes() {
    let mut hooks = SwiftHooks {
        window_host: true,
        modal_sheets: true,
        route_detents: vec![(2, vec!["large".into()])],
        ..Default::default()
    };
    hooks.owner.enabled = true;
    let mut output = String::new();
    hooks.emit(&mut output);
    assert!(!output.contains("refreshFitDetents"));
    hooks
        .route_detents
        .push((3, vec!["fit-content".into(), "large".into()]));
    output.clear();
    hooks.emit(&mut output);
    assert!(output.contains("refreshFitDetents") && output.contains("invalidateDetents()"));
    assert!(output.contains("[3] as [UInt32]") && output.contains("Bool { route != 0 }"));
}

#[test]
fn box_shadow_transform_hook_is_emitted_only_when_selected() {
    let mut plain = String::new();
    SwiftHooks::default().emit(&mut plain);
    assert!(!plain.contains("syncBoxShadowTransformHook"));
    assert!(!plain.contains("BoxShadow"));

    let mut wired = String::new();
    SwiftHooks {
        box_shadow: true,
        ..SwiftHooks::default()
    }
    .emit(&mut wired);
    assert!(wired.contains(
        "@MainActor @inline(__always) func syncBoxShadowTransformHook(_ view: SessionView, _ id: UInt32, _ transform: CATransform3D) { view.syncBoxShadowTransform(id, transform) }"
    ));
}
