use exact_scene::motion::{encode_base64_wire, WireAnim, WireEasing, WireStop};

fn wire(enter: &[WireAnim], exit: &[WireAnim]) -> String {
    encode_base64_wire(enter, exit).expect("encode valid EXKA wire")
}

fn op_stop(offset: f32, opacity: f32) -> WireStop {
    WireStop {
        offset,
        easing: None,
        opacity: Some(opacity),
        translate: None,
        scale: None,
        rotate: None,
        background: None,
    }
}

pub(crate) fn swift_checks() -> String {
    // 1. Presentation-layer declaration order: spec 0 (1s both opacity 0->0.4 + scale 0.8->1.2),
    //    spec 1 (100ms both opacity 0->0.9).
    let decl_pres_wire = wire(
        &[
            WireAnim {
                name: "slowOpScale".into(),
                duration_ms: 1000.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: Some(0.0),
                        translate: None,
                        scale: Some(0.8),
                        rotate: None,
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: Some(0.4),
                        translate: None,
                        scale: Some(1.2),
                        rotate: None,
                        background: None,
                    },
                ],
            },
            WireAnim {
                name: "fastOp".into(),
                duration_ms: 100.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.0), op_stop(1.0, 0.9)],
            },
        ],
        &[],
    );

    // 2a. Completed fill-mode: none %-translate does not replay on resize.
    let none_pct_wire = wire(
        &[WireAnim {
            name: "nonePct".into(),
            duration_ms: 30.0,
            delay_ms: 0.0,
            iterations: 1.0,
            infinite: false,
            paused: false,
            direction: 0,
            fill_mode: 0,
            easing: WireEasing::Linear,
            stops: vec![
                WireStop {
                    offset: 0.0,
                    easing: None,
                    opacity: None,
                    translate: Some([0.0, 0.0, 0.0, 0.0]),
                    scale: None,
                    rotate: None,
                    background: None,
                },
                WireStop {
                    offset: 1.0,
                    easing: None,
                    opacity: None,
                    translate: Some([0.0, 0.0, 50.0, 0.0]),
                    scale: None,
                    rotate: None,
                    background: None,
                },
            ],
        }],
        &[],
    );

    // 2b. Completed fill-mode: none background-color does not replay on Dark Mode toggle.
    let none_bg_wire = wire(
        &[WireAnim {
            name: "noneBg".into(),
            duration_ms: 30.0,
            delay_ms: 0.0,
            iterations: 1.0,
            infinite: false,
            paused: false,
            direction: 0,
            fill_mode: 0,
            easing: WireEasing::Linear,
            stops: vec![
                WireStop {
                    offset: 0.0,
                    easing: None,
                    opacity: None,
                    translate: None,
                    scale: None,
                    rotate: None,
                    background: Some([0xff00_00ff, 0x00ff_00ff]),
                },
                WireStop {
                    offset: 1.0,
                    easing: None,
                    opacity: None,
                    translate: None,
                    scale: None,
                    rotate: None,
                    background: Some([0x0000_ffff, 0xffff_00ff]),
                },
            ],
        }],
        &[],
    );

    // 4. Zero-duration infinite: `fade 0s linear 140ms infinite both` and `0ms infinite forwards`.
    let zero_dur_inf_delay_both_wire = wire(
        &[WireAnim {
            name: "zdInfBoth".into(),
            duration_ms: 0.0,
            delay_ms: 140.0,
            iterations: 0.0,
            infinite: true,
            paused: false,
            direction: 0,
            fill_mode: 3,
            easing: WireEasing::Linear,
            stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
        }],
        &[],
    );
    let zero_dur_inf_fwd_wire = wire(
        &[WireAnim {
            name: "zdInfFwd".into(),
            duration_ms: 0.0,
            delay_ms: 0.0,
            iterations: 0.0,
            infinite: true,
            paused: false,
            direction: 0,
            fill_mode: 1,
            easing: WireEasing::Linear,
            stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
        }],
        &[],
    );

    // 6c. Delayed zero-duration exit with fill=both holds before-phase 0.2 during delay.
    let exit_zero_dur_delay_both_wire = wire(
        &[],
        &[WireAnim {
            name: "exitZdBoth".into(),
            duration_ms: 0.0,
            delay_ms: 120.0,
            iterations: 1.0,
            infinite: false,
            paused: false,
            direction: 0,
            fill_mode: 3,
            easing: WireEasing::Linear,
            stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
        }],
    );

    // Round-4 fixtures:
    // R4-1a. Short forwards opacity+background for elapsed flush + resting supersede restore.
    let r4_elapsed_op_bg_wire = wire(
        &[WireAnim {
            name: "r4OpBg".into(),
            duration_ms: 30.0,
            delay_ms: 0.0,
            iterations: 1.0,
            infinite: false,
            paused: false,
            direction: 0,
            fill_mode: 1,
            easing: WireEasing::Linear,
            stops: vec![
                WireStop {
                    offset: 0.0,
                    easing: None,
                    opacity: Some(0.2),
                    translate: None,
                    scale: None,
                    rotate: None,
                    background: Some([0xff00_00ff, 0xff00_00ff]),
                },
                WireStop {
                    offset: 1.0,
                    easing: None,
                    opacity: Some(0.8),
                    translate: None,
                    scale: None,
                    rotate: None,
                    background: Some([0x0000_ffff, 0x0000_ffff]),
                },
            ],
        }],
        &[],
    );

    // R4-1b. Short forwards translate for reapplyTransforms elapsed flush + baseTransform restore.
    let r4_elapsed_tr_wire = wire(
        &[WireAnim {
            name: "r4Tr".into(),
            duration_ms: 30.0,
            delay_ms: 0.0,
            iterations: 1.0,
            infinite: false,
            paused: false,
            direction: 0,
            fill_mode: 1,
            easing: WireEasing::Linear,
            stops: vec![
                WireStop {
                    offset: 0.0,
                    easing: None,
                    opacity: None,
                    translate: Some([0.0, 0.0, 0.0, 0.0]),
                    scale: None,
                    rotate: None,
                    background: None,
                },
                WireStop {
                    offset: 1.0,
                    easing: None,
                    opacity: None,
                    translate: Some([50.0, 0.0, 0.0, 0.0]),
                    scale: None,
                    rotate: None,
                    background: None,
                },
            ],
        }],
        &[],
    );

    // R4-2. Completed opacity+bg pose alongside running rotate track (for revision while pressed).
    let r4_pressed_pose_wire = wire(
        &[
            WireAnim {
                name: "r4DoneOpBg".into(),
                duration_ms: 100.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 1,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: Some(0.2),
                        translate: None,
                        scale: None,
                        rotate: None,
                        background: Some([0xff00_00ff, 0xff00_00ff]),
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: Some(0.65),
                        translate: None,
                        scale: None,
                        rotate: None,
                        background: Some([0x0000_ffff, 0x0000_ffff]),
                    },
                ],
            },
            WireAnim {
                name: "r4RunRot".into(),
                duration_ms: 2000.0,
                delay_ms: 0.0,
                iterations: 0.0,
                infinite: true,
                paused: false,
                direction: 0,
                fill_mode: 0,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: None,
                        rotate: Some(0.0),
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: None,
                        rotate: Some(360.0),
                        background: None,
                    },
                ],
            },
        ],
        &[],
    );

    // R4-3. Delayed non-zero exits with fill=both, backwards, and forwards.
    let r4_delayed_exit_fills_wire = wire(
        &[],
        &[
            WireAnim {
                name: "exBoth".into(),
                duration_ms: 200.0,
                delay_ms: 120.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.3), op_stop(1.0, 0.0)],
            },
            WireAnim {
                name: "exBack".into(),
                duration_ms: 200.0,
                delay_ms: 120.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 2,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: Some(0.8),
                        rotate: None,
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: Some(1.0),
                        rotate: None,
                        background: None,
                    },
                ],
            },
            WireAnim {
                name: "exFwd".into(),
                duration_ms: 200.0,
                delay_ms: 120.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 1,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: None,
                        rotate: Some(0.0),
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: None,
                        rotate: Some(45.0),
                        background: None,
                    },
                ],
            },
        ],
    );

    // R4-4. Delayed zero-duration exit (0s 140ms both 0.2->0.8) alongside longer exit (700ms).
    let r4_delayed_zd_plus_long_exit_wire = wire(
        &[],
        &[
            WireAnim {
                name: "exZd".into(),
                duration_ms: 0.0,
                delay_ms: 140.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
            },
            WireAnim {
                name: "exGrow".into(),
                duration_ms: 700.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: Some(1.0),
                        rotate: None,
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: Some(1.5),
                        rotate: None,
                        background: None,
                    },
                ],
            },
        ],
    );

    // R4-5a. Earlier running opacity+scale overridden on opacity by later paused spec.
    let r4_override_paused_wire = wire(
        &[
            WireAnim {
                name: "slowOpScale".into(),
                duration_ms: 1000.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: Some(0.0),
                        translate: None,
                        scale: Some(0.8),
                        rotate: None,
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: Some(0.4),
                        translate: None,
                        scale: Some(1.2),
                        rotate: None,
                        background: None,
                    },
                ],
            },
            WireAnim {
                name: "pausedOp".into(),
                duration_ms: 400.0,
                delay_ms: -200.0,
                iterations: 1.0,
                infinite: false,
                paused: true,
                direction: 0,
                fill_mode: 0,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
            },
        ],
        &[],
    );

    // R4-5b. Earlier running opacity+scale overridden on opacity by later delayed-zero-active spec.
    let r4_override_zd_wire = wire(
        &[
            WireAnim {
                name: "slowOpScale".into(),
                duration_ms: 1000.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: Some(0.0),
                        translate: None,
                        scale: Some(0.8),
                        rotate: None,
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: Some(0.4),
                        translate: None,
                        scale: Some(1.2),
                        rotate: None,
                        background: None,
                    },
                ],
            },
            WireAnim {
                name: "zdBothOp".into(),
                duration_ms: 0.0,
                delay_ms: 140.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
            },
        ],
        &[],
    );

    // R5-1. Temporary backwards-only delayed zero-duration overlay uncovers earlier running track.
    let r5_backwards_uncover_wire = wire(
        &[
            WireAnim {
                name: "slowOp".into(),
                duration_ms: 260.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 3,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.0), op_stop(1.0, 0.4)],
            },
            WireAnim {
                name: "tempBackwards".into(),
                duration_ms: 0.0,
                delay_ms: 80.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 2,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.2), op_stop(1.0, 0.8)],
            },
        ],
        &[],
    );

    // R4-6a. Multi-spec resize: completed fade (30ms forwards) + running %-translate loop.
    let r4_multi_resize_wire = wire(
        &[
            WireAnim {
                name: "doneFade".into(),
                duration_ms: 30.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 1,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.1), op_stop(1.0, 0.75)],
            },
            WireAnim {
                name: "loopPct".into(),
                duration_ms: 1000.0,
                delay_ms: 0.0,
                iterations: 0.0,
                infinite: true,
                paused: false,
                direction: 0,
                fill_mode: 0,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: None,
                        translate: Some([0.0, 0.0, 0.0, 0.0]),
                        scale: None,
                        rotate: None,
                        background: None,
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: None,
                        translate: Some([0.0, 0.0, 50.0, 0.0]),
                        scale: None,
                        rotate: None,
                        background: None,
                    },
                ],
            },
        ],
        &[],
    );

    // R4-6b. Multi-spec Dark Mode: completed fade (30ms forwards) + running light-dark bg loop.
    let r4_multi_dark_wire = wire(
        &[
            WireAnim {
                name: "doneFade".into(),
                duration_ms: 30.0,
                delay_ms: 0.0,
                iterations: 1.0,
                infinite: false,
                paused: false,
                direction: 0,
                fill_mode: 1,
                easing: WireEasing::Linear,
                stops: vec![op_stop(0.0, 0.1), op_stop(1.0, 0.75)],
            },
            WireAnim {
                name: "loopBg".into(),
                duration_ms: 1000.0,
                delay_ms: 0.0,
                iterations: 0.0,
                infinite: true,
                paused: false,
                direction: 0,
                fill_mode: 0,
                easing: WireEasing::Linear,
                stops: vec![
                    WireStop {
                        offset: 0.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: None,
                        rotate: None,
                        background: Some([0xff00_00ff, 0x00ff_00ff]),
                    },
                    WireStop {
                        offset: 1.0,
                        easing: None,
                        opacity: None,
                        translate: None,
                        scale: None,
                        rotate: None,
                        background: Some([0x0000_ffff, 0xffff_00ff]),
                    },
                ],
            },
        ],
        &[],
    );

    format!(
        r#"
  // --- 14. Round-3 Fix 1: Presentation-layer declaration order while earlier spec still runs ---
  let declPresWire = {decl_pres_wire:?}
  let dpId: UInt32 = 50
  let dpView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  session.addSubview(dpView)
  session.views[dpId] = dpView
  snap.nodes[dpId] = ExactSceneNode(node: dpId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[dpId] = ExactSceneKeyframeAnim(node: dpId, flags: 1)
  snap.keyframeWires[dpId] = Array(declPresWire.utf8)
  session.syncMotionApply([dpId])
  let dpSlowOp = dpView.layer.animation(forKey: "exact.keyframe.0.opacity")
  let dpSlowScale = dpView.layer.animation(forKey: "exact.keyframe.0.transform.scale")
  let dpFastOp = dpView.layer.animation(forKey: "exact.keyframe.1.opacity")
  check(dpSlowOp != nil && dpSlowScale != nil && dpFastOp != nil, "both specs attached with opacity + scale")
  CATransaction.flush()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
  // Spec 1 completes while spec 0 is still running -> spec 0's overridden opacity track MUST be removed!
  dpFastOp!.delegate!.animationDidStop!(dpFastOp!, finished: true)
  CATransaction.flush()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
  check(dpView.layer.animation(forKey: "exact.keyframe.1.opacity") == nil, "completed spec 1 opacity removed")
  check(dpView.layer.animation(forKey: "exact.keyframe.0.opacity") == nil, "overridden earlier spec 0 opacity must be removed so presentation layer keeps 0.9")
  let remainingScale = dpView.layer.animation(forKey: "exact.keyframe.0.transform.scale")
  check(remainingScale != nil && remainingScale!.delegate != nil, "non-overridden earlier spec 0 scale track must keep running with delegate")
  let presOp = dpView.layer.presentation()?.opacity ?? dpView.layer.opacity
  check(abs(presOp - 0.9) < 0.02, "presentation opacity must match spec 1 committed 0.9 while spec 0 runs, got \(presOp)")
  // Spec 0 later finishes its non-overridden scale track -> commits scale=1.2 while preserving opacity=0.9!
  remainingScale!.delegate!.animationDidStop!(remainingScale!, finished: true)
  check(abs(dpView.alpha - 0.9) < 0.01, "after spec 0 finishes, opacity stays 0.9, got \(dpView.alpha)")
  check(abs(dpView.layer.transform.m11 - 1.2) < 0.01, "after spec 0 finishes, non-overridden scale commits 1.2, got \(dpView.layer.transform.m11)")

  // --- 15. Round-3 Fix 2: Completed fill-mode: none does NOT replay on resize or Dark Mode ---
  let nonePctWire = {none_pct_wire:?}
  let npId: UInt32 = 51
  let npView = UIView(frame: CGRect(x: 0, y: 0, width: 200, height: 40))
  session.addSubview(npView)
  session.views[npId] = npView
  snap.nodes[npId] = ExactSceneNode(node: npId, generation: 1, width: 200, height: 40)
  snap.keyframeAnims[npId] = ExactSceneKeyframeAnim(node: npId, flags: 1)
  snap.keyframeWires[npId] = Array(nonePctWire.utf8)
  session.syncMotionApply([npId])
  check(npView.layer.animation(forKey: "exact.keyframe.0.transform.translation.x") != nil, "none %-translate attached")
  usleep(55_000)
  npView.bounds.size = CGSize(width: 400, height: 40)
  snap.nodes[npId] = ExactSceneNode(node: npId, generation: 1, width: 400, height: 40)
  session.syncMotionApply([npId])
  check(npView.layer.animation(forKey: "exact.keyframe.0.transform.translation.x") == nil, "completed fill-mode: none %-translate MUST NOT replay on resize")

  let noneBgWire = {none_bg_wire:?}
  let nbId: UInt32 = 52
  let nbView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  session.addSubview(nbView)
  session.views[nbId] = nbView
  snap.nodes[nbId] = ExactSceneNode(node: nbId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[nbId] = ExactSceneKeyframeAnim(node: nbId, flags: 1)
  snap.keyframeWires[nbId] = Array(noneBgWire.utf8)
  session.syncMotionApply([nbId])
  check(nbView.layer.animation(forKey: "exact.keyframe.0.backgroundColor") != nil, "none bg anim attached")
  usleep(55_000)
  session.overrideUserInterfaceStyle = .dark
  session.refreshMotionAppearance()
  check(nbView.layer.animation(forKey: "exact.keyframe.0.backgroundColor") == nil, "completed fill-mode: none background-color MUST NOT replay on Dark Mode toggle")
  session.overrideUserInterfaceStyle = .light

  // --- 16. Round-3 Fix 3: Dropping HAS_SCALE mid-press restores transform + boxShadow, and !interactive uses previousRow ---
  let dropId: UInt32 = 53
  let dropCtrl = UIControl(frame: CGRect(x: 10, y: 10, width: 140, height: 44))
  dropCtrl.tag = Int(dropId)
  let dropPaint = CALayer()
  suppressLayerActions(dropPaint)
  dropPaint.frame = dropCtrl.frame
  dropPaint.backgroundColor = UIColor.white.cgColor
  session.layer.addSublayer(dropPaint)
  session.addSubview(dropCtrl)
  session.views[dropId] = dropCtrl
  session.layers[dropId] = dropPaint
  snap.nodes[dropId] = ExactSceneNode(node: dropId, generation: 1, width: 140, height: 44)
  snap.paints[dropId] = ExactScenePaint(node: dropId, background_light: 0xffffffff, background_dark: 0x111111ff)
  snap.pressFeedback[dropId] = ExactScenePressFeedback(
    node: dropId, opacity: 0.5, scale: 0.90, bg_light: 0x224466ff, bg_dark: 0x664422ff,
    flags: MotionPressFlag.hasOpacity | MotionPressFlag.hasScale | MotionPressFlag.hasBg
  )
  session.syncMotionApply([dropId])
  triggerEvent(dropCtrl, .touchDown)
  check(abs(dropCtrl.layer.transform.m11 - 0.90) < 0.001, "mid-press initial scale=0.90")
  check(abs(dropPaint.transform.m11 - 0.90) < 0.001, "mid-press initial paintLayer scale=0.90")
  check(session.shadowTransforms[dropId] != nil && abs(session.shadowTransforms[dropId]!.m11 - 0.90) < 0.001, "mid-press initial boxShadow scale=0.90")
  // Drop HAS_SCALE and HAS_BG while still pressed -> transform + paintLayer + boxShadow MUST restore to 1.0!
  snap.pressFeedback[dropId] = ExactScenePressFeedback(
    node: dropId, opacity: 0.6, scale: 1.0, bg_light: 0, bg_dark: 0,
    flags: MotionPressFlag.hasOpacity
  )
  session.syncMotionApply([dropId])
  check(abs(dropCtrl.layer.transform.m11 - 1.0) < 0.001, "dropping HAS_SCALE mid-press must restore view transform scale to 1.0, got \(dropCtrl.layer.transform.m11)")
  check(abs(dropPaint.transform.m11 - 1.0) < 0.001, "dropping HAS_SCALE mid-press must restore paintLayer scale to 1.0, got \(dropPaint.transform.m11)")
  check(abs(session.shadowTransforms[dropId]!.m11 - 1.0) < 0.001, "dropping HAS_SCALE mid-press must restore boxShadow scale to 1.0, got \(session.shadowTransforms[dropId]!.m11)")
  check(abs(dropCtrl.alpha - 0.6) < 0.01, "remaining HAS_CAPACITY opacity channel still applies 0.6, got \(dropCtrl.alpha)")
  // Disable mid-press while ALSO changing row to drop HAS_OPACITY -> must restore opacity via previousRow!
  dropCtrl.isEnabled = false
  snap.pressFeedback[dropId] = ExactScenePressFeedback(
    node: dropId, opacity: 1.0, scale: 0.85, bg_light: 0, bg_dark: 0,
    flags: MotionPressFlag.hasScale
  )
  session.syncMotionApply([dropId])
  check(abs(dropCtrl.alpha - 1.0) < 0.01, "!interactive mid-press must restore alpha via previousRow to 1.0, got \(dropCtrl.alpha)")
  check(abs(dropCtrl.layer.transform.m11 - 1.0) < 0.001, "!interactive mid-press must not apply new scale")

  // --- 17. Round-3 Fix 4: duration=0 infinite (normal + Reduce Motion) ---
  check(MotionHost.finalDirectedProgress(direction: 0, iterations: 0, infinite: true) == 1.0, "infinite normal -> 1.0")
  check(MotionHost.finalDirectedProgress(direction: 1, iterations: 0, infinite: true) == 0.0, "infinite reverse -> 0.0")
  check(MotionHost.finalDirectedProgress(direction: 2, iterations: 0, infinite: true) == 1.0, "infinite alternate -> 1.0")
  check(MotionHost.finalDirectedProgress(direction: 3, iterations: 0, infinite: true) == 0.0, "infinite alternate-reverse -> 0.0")

  let zeroDurInfDelayBothWire = {zero_dur_inf_delay_both_wire:?}
  let zeroDurInfFwdWire = {zero_dur_inf_fwd_wire:?}
  let zdiId: UInt32 = 54
  let zdiView = UIView(frame: CGRect(x: 0, y: 0, width: 80, height: 40))
  session.addSubview(zdiView)
  session.views[zdiId] = zdiView
  snap.nodes[zdiId] = ExactSceneNode(node: zdiId, generation: 1, width: 80, height: 40)
  snap.keyframeAnims[zdiId] = ExactSceneKeyframeAnim(node: zdiId, flags: 1)

  // 17a. fade 0s linear 140ms infinite both (normal mode)
  snap.keyframeWires[zdiId] = Array(zeroDurInfDelayBothWire.utf8)
  session.syncMotionApply([zdiId])
  let zdiDelay = zdiView.layer.animation(forKey: "exact.keyframe.0.delay")
  check(zdiDelay != nil, "0s 140ms infinite both schedules delayed completion")
  check(abs(zdiView.alpha - 0.2) < 0.01, "0s 140ms infinite both holds 0.2 at t=0, got \(zdiView.alpha)")
  zdiDelay!.delegate!.animationDidStop!(zdiDelay!, finished: true)
  check(abs(zdiView.alpha - 0.8) < 0.01, "0s 140ms infinite both commits 0.8 (not 0.2) after delay, got \(zdiView.alpha)")

  // 17b. fade 0s linear 140ms infinite both (Reduce Motion)
  zdiView.alpha = 1.0
  host.reduceMotionOverride = true
  session.syncMotionApply([zdiId])
  check(abs(zdiView.alpha - 0.8) < 0.01, "Reduce Motion 0s 140ms infinite both must commit 0.8, got \(zdiView.alpha)")
  host.reduceMotionOverride = false

  // 17c. duration=0ms infinite forwards (normal + Reduce Motion)
  zdiView.alpha = 1.0
  snap.keyframeWires[zdiId] = Array(zeroDurInfFwdWire.utf8)
  session.syncMotionApply([zdiId])
  check(zdiView.layer.animation(forKey: "exact.keyframe.0.opacity") == nil, "0ms infinite forwards attaches no CA anim")
  check(abs(zdiView.alpha - 0.8) < 0.01, "0ms infinite forwards commits 0.8, got \(zdiView.alpha)")
  zdiView.alpha = 1.0
  host.reduceMotionOverride = true
  session.syncMotionApply([zdiId])
  check(abs(zdiView.alpha - 0.8) < 0.01, "Reduce Motion 0ms infinite forwards commits 0.8, got \(zdiView.alpha)")
  host.reduceMotionOverride = false

  // --- 18. Round-3 Fix 5: Layer-tier departing parent preserves child exit ghost ---
  let navPopContainer = CALayer()
  session.layer.addSublayer(navPopContainer)
  let layerParentId: UInt32 = 55
  let layerParent = CALayer()
  suppressLayerActions(layerParent)
  layerParent.frame = CGRect(x: 0, y: 0, width: 200, height: 100)
  navPopContainer.addSublayer(layerParent)
  session.layers[layerParentId] = layerParent
  snap.nodes[layerParentId] = ExactSceneNode(node: layerParentId, generation: 1, width: 200, height: 100)

  let layerChildId: UInt32 = 56
  let layerChild = CALayer()
  suppressLayerActions(layerChild)
  layerChild.frame = CGRect(x: 10, y: 10, width: 80, height: 40)
  layerChild.backgroundColor = UIColor.systemTeal.cgColor
  layerParent.addSublayer(layerChild)
  session.layers[layerChildId] = layerChild
  snap.nodes[layerChildId] = ExactSceneNode(node: layerChildId, generation: 1, width: 80, height: 40)
  snap.parents[layerChildId] = Int64(layerParentId)
  snap.keyframeAnims[layerChildId] = ExactSceneKeyframeAnim(node: layerChildId, flags: 2)
  snap.keyframeWires[layerChildId] = Array(exitWire.utf8)
  session.syncMotionApply([layerChildId])

  let ghostsBeforeLayerChild = host.activeGhostCount
  snap.nodes.removeValue(forKey: layerChildId)
  session.prepareExitMotion(layerChildId)
  session.retireMotion(layerChildId)
  check(host.activeGhostCount == ghostsBeforeLayerChild + 1, "layer-tier child exit spawns ghost on layerParent")
  let layerChildGhost = layerParent.sublayers?.last
  check(layerChildGhost != nil && layerChildGhost !== layerChild, "child exit ghost attached to layerParent")

  // Departing layer-tier parent (views[layerParentId] == nil, layers[layerParentId] != nil) MUST preserve ghost!
  session.departingLayers.insert(navPopContainer)
  session.retireMotion(layerParentId)
  check(layerChildGhost!.superlayer === layerParent, "layer-tier departing parent must preserve active child exit ghost")
  session.departingLayers.removeAll()
  session.retireMotion(layerParentId)
  check(layerChildGhost!.superlayer == nil, "non-departing retireMotion on layer-tier parent prunes child ghost")
  session.layers.removeValue(forKey: layerChildId)
  session.layers.removeValue(forKey: layerParentId)
  navPopContainer.removeFromSuperlayer()

  // --- 19. Round-3 Fix 6b: Mid-flight resting opacity change + pause holds elapsed ~0.25, NOT 0.95 ---
  let supId: UInt32 = 57
  let supView = UIView(frame: CGRect(x: 0, y: 0, width: 80, height: 40))
  session.addSubview(supView)
  session.views[supId] = supView
  snap.nodes[supId] = ExactSceneNode(node: supId, generation: 1, width: 80, height: 40)
  snap.keyframeAnims[supId] = ExactSceneKeyframeAnim(node: supId, flags: 1)
  snap.keyframeWires[supId] = Array(pauseToggleRunningWire.utf8)
  session.syncMotionApply([supId])
  usleep(45_000)
  // Change resting opacity mid-flight while enter animation is still running!
  snap.effects[supId] = ExactSceneEffect(node: supId, opacity: 0.95)
  supView.alpha = 0.95
  session.syncMotionApply([supId])
  usleep(55_000) // ~100ms total of 400ms -> ~0.25 progress
  snap.keyframeWires[supId] = Array(pauseTogglePausedWire.utf8)
  session.syncMotionApply([supId])
  check(supView.alpha > 0.12 && supView.alpha < 0.65,
    "resting opacity change mid-flight followed by pause must hold elapsed progress (~0.25), NOT resting 0.95; got \(supView.alpha)")

  // --- 20. Round-3 Fix 6c: Delayed zero-duration exit ghost with fill=both holds 0.2 during delay ---
  let exitZdBothWire = {exit_zero_dur_delay_both_wire:?}
  let ezdId: UInt32 = 58
  let ezdView = UIView(frame: CGRect(x: 10, y: 10, width: 80, height: 40))
  ezdView.alpha = 1.0
  ezdView.backgroundColor = .systemPurple
  session.addSubview(ezdView)
  session.views[ezdId] = ezdView
  snap.nodes[ezdId] = ExactSceneNode(node: ezdId, generation: 1, width: 80, height: 40)
  snap.keyframeAnims[ezdId] = ExactSceneKeyframeAnim(node: ezdId, flags: 2)
  snap.keyframeWires[ezdId] = Array(exitZdBothWire.utf8)
  session.syncMotionApply([ezdId])
  let ghostsBeforeEzd = host.activeGhostCount
  snap.nodes.removeValue(forKey: ezdId)
  session.prepareExitMotion(ezdId)
  session.retireMotion(ezdId)
  check(host.activeGhostCount == ghostsBeforeEzd + 1, "delayed zero-duration exit spawns ghost")
  let ezdGhost = session.layer.sublayers?.last
  check(ezdGhost != nil && ezdGhost !== ezdView.layer, "delayed zero-duration exit ghost inserted")
  check(abs(ezdGhost!.opacity - 0.2) < 0.01, "delayed zero-duration exit with fill=both must hold before-phase 0.2 at t=0, got \(ezdGhost!.opacity)")
  check(ezdGhost!.animation(forKey: "exact.keyframe.0.delay") != nil, "delayed zero-duration exit ghost schedules delay timer")
  ezdView.removeFromSuperview()
  session.views.removeValue(forKey: ezdId)

  // --- 21. Round-4 P1 #1: Elapsed forwards flushed right before resting opacity/bg/translate change ---
  let r4ElapsedOpBgWire = {r4_elapsed_op_bg_wire:?}
  let r4OpId: UInt32 = 59
  let r4OpView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  let r4OpPaint = CALayer()
  suppressLayerActions(r4OpPaint)
  r4OpPaint.frame = r4OpView.frame
  session.layer.addSublayer(r4OpPaint)
  session.addSubview(r4OpView)
  session.views[r4OpId] = r4OpView
  session.layers[r4OpId] = r4OpPaint
  snap.nodes[r4OpId] = ExactSceneNode(node: r4OpId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[r4OpId] = ExactSceneKeyframeAnim(node: r4OpId, flags: 1)
  snap.keyframeWires[r4OpId] = Array(r4ElapsedOpBgWire.utf8)
  session.syncMotionApply([r4OpId])
  usleep(55_000) // Elapse 30ms forwards anim WITHOUT firing animationDidStop
  snap.effects[r4OpId] = ExactSceneEffect(node: r4OpId, opacity: 0.45)
  snap.paints[r4OpId] = ExactScenePaint(node: r4OpId, background_light: 0x00ff_00ff, background_dark: 0x00ff_00ff)
  r4OpView.alpha = 0.45
  r4OpPaint.opacity = 0.45
  r4OpPaint.backgroundColor = UIColor(red: 0, green: 1, blue: 0, alpha: 1).cgColor
  session.syncMotionApply([r4OpId])
  check(abs(r4OpView.alpha - 0.45) < 0.01 && abs(r4OpPaint.opacity - 0.45) < 0.01,
    "R4 P1#1: resting opacity after elapsed forwards must restore 0.45, got view=\(r4OpView.alpha) paint=\(r4OpPaint.opacity)")
  let r4BgComps = r4OpPaint.backgroundColor?.components ?? []
  check(r4BgComps.count == 4 && r4BgComps[0] < 0.05 && r4BgComps[1] > 0.95 && r4BgComps[2] < 0.05,
    "R4 P1#1: resting bg after elapsed forwards must restore green, got \(r4BgComps)")

  let r4ElapsedTrWire = {r4_elapsed_tr_wire:?}
  let r4TrId: UInt32 = 60
  let r4TrView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  let r4TrPaint = CALayer()
  suppressLayerActions(r4TrPaint)
  r4TrPaint.frame = r4TrView.frame
  session.layer.addSublayer(r4TrPaint)
  session.addSubview(r4TrView)
  session.views[r4TrId] = r4TrView
  session.layers[r4TrId] = r4TrPaint
  snap.nodes[r4TrId] = ExactSceneNode(node: r4TrId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[r4TrId] = ExactSceneKeyframeAnim(node: r4TrId, flags: 1)
  snap.keyframeWires[r4TrId] = Array(r4ElapsedTrWire.utf8)
  session.syncMotionApply([r4TrId])
  usleep(55_000) // Elapse 30ms forwards translate WITHOUT firing animationDidStop
  let r4NewTr = ExactSceneTransform(node: r4TrId, tx: 120, ty: 15, tx_pct: 0, ty_pct: 0, tz: 0)
  snap.transforms[r4TrId] = r4NewTr
  r4TrView.layer.transform = CATransform3DMakeTranslation(120, 15, 0)
  r4TrPaint.transform = CATransform3DMakeTranslation(120, 15, 0)
  session.reapplyMotionTransforms(MockRevision(transforms: [r4NewTr]))
  check(abs(r4TrView.layer.transform.m41 - 120.0) < 0.01 && abs(r4TrPaint.transform.m41 - 120.0) < 0.01,
    "R4 P1#1: reapplyTransforms after elapsed forwards translate must restore baseTransform tx=120, got view=\(r4TrView.layer.transform.m41) paint=\(r4TrPaint.transform.m41)")
  check(session.shadowTransforms[r4TrId] != nil && abs(session.shadowTransforms[r4TrId]!.m41 - 120.0) < 0.01,
    "R4 P1#1: reapplyTransforms restore must sync boxShadow to tx=120")

  // --- 22. Round-4 P1 #2: Revision while pressed preserves non-press committedPose (empty & running keys) ---
  let r4PressedPoseWire = {r4_pressed_pose_wire:?}
  let r4Pr1Id: UInt32 = 61
  let r4Pr1Ctrl = UIControl(frame: CGRect(x: 0, y: 0, width: 120, height: 44))
  r4Pr1Ctrl.tag = Int(r4Pr1Id)
  session.addSubview(r4Pr1Ctrl)
  session.views[r4Pr1Id] = r4Pr1Ctrl
  snap.nodes[r4Pr1Id] = ExactSceneNode(node: r4Pr1Id, generation: 1, width: 120, height: 44)
  snap.keyframeAnims[r4Pr1Id] = ExactSceneKeyframeAnim(node: r4Pr1Id, flags: 1)
  snap.keyframeWires[r4Pr1Id] = Array(r4ElapsedOpBgWire.utf8)
  snap.pressFeedback[r4Pr1Id] = ExactScenePressFeedback(
    node: r4Pr1Id, opacity: 1.0, scale: 0.90, bg_light: 0, bg_dark: 0, flags: MotionPressFlag.hasScale
  )
  session.syncMotionApply([r4Pr1Id])
  let r4Pr1Op = r4Pr1Ctrl.layer.animation(forKey: "exact.keyframe.0.opacity")!
  r4Pr1Op.delegate!.animationDidStop!(r4Pr1Op, finished: true)
  triggerEvent(r4Pr1Ctrl, .touchDown)
  // Simulate revision resetting resting view properties while still pressed (keys.isEmpty):
  r4Pr1Ctrl.alpha = 1.0
  r4Pr1Ctrl.layer.backgroundColor = UIColor.white.cgColor
  r4Pr1Ctrl.layer.transform = CATransform3DIdentity
  session.syncMotionApply([r4Pr1Id])
  check(abs(r4Pr1Ctrl.alpha - 0.8) < 0.01, "R4 P1#2 (keys.isEmpty): revision while pressed must preserve non-press opacity=0.8, got \(r4Pr1Ctrl.alpha)")
  let r4Pr1Bg = r4Pr1Ctrl.layer.backgroundColor?.components ?? []
  check(r4Pr1Bg.count == 4 && r4Pr1Bg[2] > 0.95 && r4Pr1Bg[0] < 0.05, "R4 P1#2 (keys.isEmpty): revision while pressed must preserve non-press blue bg, got \(r4Pr1Bg)")
  check(abs(r4Pr1Ctrl.layer.transform.m11 - 0.90) < 0.001, "R4 P1#2 (keys.isEmpty): press scale=0.90 preserved, got \(r4Pr1Ctrl.layer.transform.m11)")

  let r4Pr2Id: UInt32 = 62
  let r4Pr2Ctrl = UIControl(frame: CGRect(x: 0, y: 0, width: 120, height: 44))
  r4Pr2Ctrl.tag = Int(r4Pr2Id)
  session.addSubview(r4Pr2Ctrl)
  session.views[r4Pr2Id] = r4Pr2Ctrl
  snap.nodes[r4Pr2Id] = ExactSceneNode(node: r4Pr2Id, generation: 1, width: 120, height: 44)
  snap.keyframeAnims[r4Pr2Id] = ExactSceneKeyframeAnim(node: r4Pr2Id, flags: 1)
  snap.keyframeWires[r4Pr2Id] = Array(r4PressedPoseWire.utf8)
  snap.pressFeedback[r4Pr2Id] = ExactScenePressFeedback(
    node: r4Pr2Id, opacity: 1.0, scale: 0.92, bg_light: 0, bg_dark: 0, flags: MotionPressFlag.hasScale
  )
  session.syncMotionApply([r4Pr2Id])
  let r4Pr2Op = r4Pr2Ctrl.layer.animation(forKey: "exact.keyframe.0.opacity")!
  r4Pr2Op.delegate!.animationDidStop!(r4Pr2Op, finished: true)
  check(r4Pr2Ctrl.layer.animation(forKey: "exact.keyframe.1.transform.rotation.z") != nil, "R4 P1#2: sibling rotate track still running")
  triggerEvent(r4Pr2Ctrl, .touchDown)
  r4Pr2Ctrl.alpha = 1.0
  r4Pr2Ctrl.layer.transform = CATransform3DIdentity
  session.syncMotionApply([r4Pr2Id])
  check(abs(r4Pr2Ctrl.alpha - 0.65) < 0.01, "R4 P1#2 (running keys): revision while pressed must preserve non-press opacity=0.65, got \(r4Pr2Ctrl.alpha)")
  check(abs(r4Pr2Ctrl.layer.transform.m11 - 0.92) < 0.001, "R4 P1#2 (running keys): press scale=0.92 preserved, got \(r4Pr2Ctrl.layer.transform.m11)")

  // --- 23. Round-4 P2 #1: Delayed non-zero exit backwards/both uses caFill == .both ---
  let r4DelayedExitFillsWire = {r4_delayed_exit_fills_wire:?}
  let r4ExFillId: UInt32 = 63
  let r4ExFillView = UIView(frame: CGRect(x: 10, y: 10, width: 80, height: 40))
  r4ExFillView.backgroundColor = .systemIndigo
  session.addSubview(r4ExFillView)
  session.views[r4ExFillId] = r4ExFillView
  snap.nodes[r4ExFillId] = ExactSceneNode(node: r4ExFillId, generation: 1, width: 80, height: 40)
  snap.keyframeAnims[r4ExFillId] = ExactSceneKeyframeAnim(node: r4ExFillId, flags: 2)
  snap.keyframeWires[r4ExFillId] = Array(r4DelayedExitFillsWire.utf8)
  session.syncMotionApply([r4ExFillId])
  snap.nodes.removeValue(forKey: r4ExFillId)
  session.prepareExitMotion(r4ExFillId)
  session.retireMotion(r4ExFillId)
  let r4ExFillGhost = session.layer.sublayers?.last
  check(r4ExFillGhost != nil && r4ExFillGhost !== r4ExFillView.layer, "R4 P2#1: delayed exit ghost spawned")
  check(r4ExFillGhost!.animation(forKey: "exact.keyframe.0.opacity")?.fillMode == .both, "R4 P2#1: fill=both exit must set caFill == .both")
  check(r4ExFillGhost!.animation(forKey: "exact.keyframe.1.transform.scale")?.fillMode == .both, "R4 P2#1: fill=backwards exit must set caFill == .both")
  check(r4ExFillGhost!.animation(forKey: "exact.keyframe.2.transform.rotation.z")?.fillMode == .forwards, "R4 P2#1: fill=forwards exit must keep caFill == .forwards")
  r4ExFillView.removeFromSuperview()
  session.views.removeValue(forKey: r4ExFillId)

  // --- 24. Round-4 P2 #2: Delayed zero-duration exit commits endpoint 0.8 while longer exit continues ---
  let r4DelayedZdLongWire = {r4_delayed_zd_plus_long_exit_wire:?}
  let r4ExZdId: UInt32 = 64
  let r4ExZdView = UIView(frame: CGRect(x: 10, y: 10, width: 80, height: 40))
  r4ExZdView.backgroundColor = .systemPink
  session.addSubview(r4ExZdView)
  session.views[r4ExZdId] = r4ExZdView
  snap.nodes[r4ExZdId] = ExactSceneNode(node: r4ExZdId, generation: 1, width: 80, height: 40)
  snap.keyframeAnims[r4ExZdId] = ExactSceneKeyframeAnim(node: r4ExZdId, flags: 2)
  snap.keyframeWires[r4ExZdId] = Array(r4DelayedZdLongWire.utf8)
  session.syncMotionApply([r4ExZdId])
  snap.nodes.removeValue(forKey: r4ExZdId)
  session.prepareExitMotion(r4ExZdId)
  session.retireMotion(r4ExZdId)
  let r4ExZdGhost = session.layer.sublayers?.last
  check(r4ExZdGhost != nil && r4ExZdGhost !== r4ExZdView.layer, "R4 P2#2: delayed zero-dur + long exit ghost spawned")
  check(abs(r4ExZdGhost!.opacity - 0.2) < 0.01, "R4 P2#2: holds before-phase 0.2 at t=0, got \(r4ExZdGhost!.opacity)")
  let r4ExDelayAnim = r4ExZdGhost!.animation(forKey: "exact.keyframe.0.delay")
  check(r4ExDelayAnim?.delegate != nil, "R4 P2#2: delayed zero-dur exit sentinel must attach completion delegate")
  check(r4ExZdGhost!.animation(forKey: "exact.keyframe.1.transform.scale") != nil, "R4 P2#2: sibling 700ms grow exit running")
  r4ExDelayAnim!.delegate!.animationDidStop!(r4ExDelayAnim!, finished: true)
  check(abs(r4ExZdGhost!.opacity - 0.8) < 0.01, "R4 P2#2: ghost must commit endpoint 0.8 at t=delay while longer exit continues, got \(r4ExZdGhost!.opacity)")
  check(r4ExZdGhost!.superlayer != nil && r4ExZdGhost!.animation(forKey: "exact.keyframe.1.transform.scale") != nil,
    "R4 P2#2: longer sibling exit continues after zero-dur exit endpoint commit")
  r4ExZdView.removeFromSuperview()
  session.views.removeValue(forKey: r4ExZdId)

  // --- 25. Round-4 P2 #3: Later paused / delayed-zero-active prunes earlier running CA track on presentation layer ---
  let r4OverridePausedWire = {r4_override_paused_wire:?}
  let r4OvPId: UInt32 = 65
  let r4OvPView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  session.addSubview(r4OvPView)
  session.views[r4OvPId] = r4OvPView
  snap.nodes[r4OvPId] = ExactSceneNode(node: r4OvPId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[r4OvPId] = ExactSceneKeyframeAnim(node: r4OvPId, flags: 1)
  snap.keyframeWires[r4OvPId] = Array(r4OverridePausedWire.utf8)
  session.syncMotionApply([r4OvPId])
  CATransaction.flush()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
  check(r4OvPView.layer.animation(forKey: "exact.keyframe.0.opacity") == nil, "R4 P2#3 (paused): overridden earlier opacity track must be pruned")
  check(r4OvPView.layer.animation(forKey: "exact.keyframe.0.transform.scale") != nil, "R4 P2#3 (paused): non-overridden earlier scale track keeps running")
  let r4OvPPres = r4OvPView.layer.presentation()?.opacity ?? r4OvPView.layer.opacity
  check(abs(r4OvPPres - 0.5) < 0.02, "R4 P2#3 (paused): presentation opacity must match later paused pose 0.5, got \(r4OvPPres)")

  let r4OverrideZdWire = {r4_override_zd_wire:?}
  let r4OvZId: UInt32 = 66
  let r4OvZView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  session.addSubview(r4OvZView)
  session.views[r4OvZId] = r4OvZView
  snap.nodes[r4OvZId] = ExactSceneNode(node: r4OvZId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[r4OvZId] = ExactSceneKeyframeAnim(node: r4OvZId, flags: 1)
  snap.keyframeWires[r4OvZId] = Array(r4OverrideZdWire.utf8)
  session.syncMotionApply([r4OvZId])
  CATransaction.flush()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
  check(r4OvZView.layer.animation(forKey: "exact.keyframe.1.opacity") != nil, "R4 P2#3 (delayedZeroActive): temporary hold opacity track must sit above earlier track")
  check(r4OvZView.layer.animation(forKey: "exact.keyframe.0.transform.scale") != nil, "R4 P2#3 (delayedZeroActive): non-overridden earlier scale track keeps running")
  check(r4OvZView.layer.animation(forKey: "exact.keyframe.1.delay") != nil, "R4 P2#3 (delayedZeroActive): delay sentinel stays attached")
  let r4OvZPres = r4OvZView.layer.presentation()?.opacity ?? r4OvZView.layer.opacity
  check(abs(r4OvZPres - 0.2) < 0.02, "R4 P2#3 (delayedZeroActive): presentation opacity must match later before-phase 0.2, got \(r4OvZPres)")

  // --- 25c. Round-5 P1: temporary backwards-only delayed zero-duration overlay uncovers earlier track ---
  let r5BackwardsWire = {r5_backwards_uncover_wire:?}
  let r5BwId: UInt32 = 69
  let r5BwView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  session.addSubview(r5BwView)
  session.views[r5BwId] = r5BwView
  snap.nodes[r5BwId] = ExactSceneNode(node: r5BwId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[r5BwId] = ExactSceneKeyframeAnim(node: r5BwId, flags: 1)
  snap.keyframeWires[r5BwId] = Array(r5BackwardsWire.utf8)
  session.syncMotionApply([r5BwId])
  CATransaction.flush()
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.025))
  let r5During = r5BwView.layer.presentation()?.opacity ?? r5BwView.layer.opacity
  check(abs(r5During - 0.2) < 0.02, "R5 backwards overlay during delay must present 0.2, got \(r5During)")
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.11))
  check(r5BwView.layer.animation(forKey: "exact.keyframe.0.opacity") != nil, "R5 backwards overlay expiry must leave earlier running track attached")
  let r5AfterDelay = r5BwView.layer.presentation()?.opacity ?? r5BwView.layer.opacity
  check(r5AfterDelay > 0.05 && r5AfterDelay < 0.39, "R5 backwards overlay expiry must uncover slow track in (0.05, 0.39), got \(r5AfterDelay)")
  RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.20))
  session.syncMotionApply([r5BwId])
  check(abs(r5BwView.alpha - 0.4) < 0.02, "R5 earlier slow track must finish at 0.4 after temporary backwards overlay, got \(r5BwView.alpha)")

  // --- 26. Round-4 P2 #4: Multi-spec resize & Dark Mode do NOT replay already-completed specs ---
  let r4MultiResizeWire = {r4_multi_resize_wire:?}
  let r4MrId: UInt32 = 67
  let r4MrView = UIView(frame: CGRect(x: 0, y: 0, width: 200, height: 40))
  session.addSubview(r4MrView)
  session.views[r4MrId] = r4MrView
  snap.nodes[r4MrId] = ExactSceneNode(node: r4MrId, generation: 1, width: 200, height: 40)
  snap.keyframeAnims[r4MrId] = ExactSceneKeyframeAnim(node: r4MrId, flags: 1)
  snap.keyframeWires[r4MrId] = Array(r4MultiResizeWire.utf8)
  session.syncMotionApply([r4MrId])
  usleep(55_000) // Let spec 0 (30ms forwards fade) complete while spec 1 (%-translate loop) keeps running
  r4MrView.bounds.size = CGSize(width: 400, height: 40)
  snap.nodes[r4MrId] = ExactSceneNode(node: r4MrId, generation: 1, width: 400, height: 40)
  session.syncMotionApply([r4MrId])
  check(r4MrView.layer.animation(forKey: "exact.keyframe.0.opacity") == nil, "R4 P2#4 (resize): already-completed spec 0 MUST NOT replay on resize")
  check(abs(r4MrView.alpha - 0.75) < 0.01, "R4 P2#4 (resize): completed spec 0 committed alpha=0.75 preserved, got \(r4MrView.alpha)")
  let r4MrTx = r4MrView.layer.animation(forKey: "exact.keyframe.1.transform.translation.x") as? CAKeyframeAnimation
  let r4MrVals = (r4MrTx?.values as? [CGFloat]) ?? []
  check(r4MrVals.count == 2 && abs(r4MrVals[1] - 200.0) < 0.01, "R4 P2#4 (resize): still-running spec 1 re-attaches with updated 50% of 400px=200, got \(r4MrVals)")

  let r4MultiDarkWire = {r4_multi_dark_wire:?}
  let r4MdId: UInt32 = 68
  let r4MdView = UIView(frame: CGRect(x: 0, y: 0, width: 100, height: 40))
  session.addSubview(r4MdView)
  session.views[r4MdId] = r4MdView
  snap.nodes[r4MdId] = ExactSceneNode(node: r4MdId, generation: 1, width: 100, height: 40)
  snap.keyframeAnims[r4MdId] = ExactSceneKeyframeAnim(node: r4MdId, flags: 1)
  snap.keyframeWires[r4MdId] = Array(r4MultiDarkWire.utf8)
  session.syncMotionApply([r4MdId])
  usleep(55_000) // Let spec 0 (30ms forwards fade) complete while spec 1 (bg loop) keeps running
  session.overrideUserInterfaceStyle = .dark
  session.refreshMotionAppearance()
  check(r4MdView.layer.animation(forKey: "exact.keyframe.0.opacity") == nil, "R4 P2#4 (dark mode): already-completed spec 0 MUST NOT replay on Dark Mode toggle")
  check(abs(r4MdView.alpha - 0.75) < 0.01, "R4 P2#4 (dark mode): completed spec 0 committed alpha=0.75 preserved, got \(r4MdView.alpha)")
  let r4MdBg = r4MdView.layer.animation(forKey: "exact.keyframe.1.backgroundColor") as? CAKeyframeAnimation
  let r4MdVals = (r4MdBg?.values ?? []).map {{ $0 as! CGColor }}
  check(r4MdVals.count == 2 && (r4MdVals[0].components?[1] ?? 0) > 0.95 && (r4MdVals[0].components?[0] ?? 1) < 0.05,
    "R4 P2#4 (dark mode): still-running spec 1 re-attaches with dark scheme colors")
  session.overrideUserInterfaceStyle = .light
"#
    )
}
