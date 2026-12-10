use super::{local_request_rows, route_turn, transaction_template, DELIVERY_MARKERS};

#[test]
fn seeded_mount_admission_requires_one_template_point() {
    let compiled = contract::compile("component App\n  view\n    text \"Mount\"\n").unwrap();
    let plan = crate::plan::Plan::new(&compiled);
    let anchor = "/*resource.mount*/";
    for template in [include_str!("mutation.js"), include_str!("resource.js")] {
        for replacement in [String::new(), anchor.repeat(2)] {
            let seed = template.replacen(anchor, &replacement, 1);
            assert!(crate::resource::request_mount(&seed, &plan)
                .unwrap_err()
                .contains(anchor));
        }
    }
}

#[test]
fn seeded_late_checkpoint_requires_both_template_points_once() {
    let template = include_str!("mutation.js");
    for anchor in ["/*control.late-save*/", "/*control.late-restore*/"] {
        for replacement in [String::new(), anchor.repeat(2)] {
            let seed = template.replacen(anchor, &replacement, 1);
            assert!(super::late_checkpoint(&seed, true)
                .unwrap_err()
                .contains(anchor));
        }
    }
}

#[test]
fn a_deferred_publication_with_a_fetch_row_keeps_delivery_helpers() {
    let app = tempfile::tempdir().unwrap();
    let app_path = app.path().canonicalize().unwrap();
    let entry = app_path.join("app.contract");
    let source = include_str!("../tests/route-loading/app.contract").replace(
        "component App:\n",
        concat!(
            "type Answer = {\n  label: string,\n}\n",
            "source unused() -> Answer:\n  url \"https://effects.invalid/answer\"\n",
            "component App\n  resource unread = unused() when false as shape Answer else empty()\n"
        ),
    );
    std::fs::write(&entry, source).unwrap();
    std::fs::write(
        app_path.join("app.json"),
        include_str!("../tests/route-loading/app.json"),
    )
    .unwrap();
    let mut checked = contract::compile_path_mapped_with_omissions(&entry, false).unwrap();
    assert_eq!(checked.0.fetches.len(), 1);
    assert_eq!(checked.0.resources.len(), 1);
    assert!(checked.0.mutations.is_empty());
    // The source row is enough to require delivery selection, even with no consumer.
    checked.0.resources = Default::default();
    let incorrectly_local = local_request_rows(&crate::plan::Plan::new(&checked.0)).unwrap_err();
    assert!(
        incorrectly_local.contains("omits request delivery for unused"),
        "{incorrectly_local}"
    );
    let site = crate::prepare_checked(
        &crate::Build {
            app: app_path.clone(),
            out: app_path.join("site"),
            development: false,
            fragment: None,
        },
        &mut crate::census::Census::default(),
        Some(&checked),
    )
    .unwrap_or_else(|findings| panic!("{findings:?}"));
    let regions = site
        .regions
        .expect("the scalar routes defer their templates");
    let path = regions["continuation"]
        .as_str()
        .unwrap()
        .trim_start_matches('/');
    let script = std::str::from_utf8(&site.files[path]).unwrap();
    for helper in ["routeGates", "deliver", "release", "schedule"] {
        assert!(
            script.contains(&format!("function {helper}(")),
            "continuation omits {helper}"
        );
    }
}

#[test]
fn seeded_local_control_selection_requires_the_declared_delivery_alternatives() {
    let source = include_str!("mutation.js");
    let local = transaction_template(source, true).unwrap();
    let full = transaction_template(source, false).unwrap();
    assert!(!local.contains("function deliver("));
    assert!(full.contains("function deliver("));
    for marker in DELIVERY_MARKERS {
        for replacement in [String::new(), marker.repeat(2)] {
            let seed = source.replacen(marker, &replacement, 1);
            assert!(transaction_template(&seed, true)
                .unwrap_err()
                .contains("delivery alternatives"));
        }
    }
}

#[test]
fn seeded_reply_recovery_requires_one_template_point() {
    let source = include_str!("mutation.js");
    let anchor = "/*reply.recovery*/";
    for reply_source in [false, true] {
        for reply_cause in [false, true] {
            let runtime = super::reply_recovery(source, reply_source, reply_cause).unwrap();
            assert_eq!(runtime.contains(",verdict=result):"), reply_source);
            assert_eq!(
                runtime.contains("reply.refused?.(turn.error)"),
                reply_source && reply_cause
            );
        }
        for replacement in [String::new(), anchor.repeat(2)] {
            let seed = source.replacen(anchor, &replacement, 1);
            assert!(super::reply_recovery(&seed, reply_source, false)
                .unwrap_err()
                .contains(anchor));
        }
    }
}

#[test]
fn seeded_host_reply_requires_one_template_point() {
    let source = include_str!("host-dev-end.js");
    let anchor = "/*reply.host*/";
    for reply_source in [false, true] {
        let runtime = super::host_reply(source, reply_source).unwrap();
        assert_eq!(runtime.contains("reply_commit_refused"), reply_source);
        for replacement in [String::new(), anchor.repeat(2)] {
            let seed = source.replacen(anchor, &replacement, 1);
            assert!(super::host_reply(&seed, reply_source)
                .unwrap_err()
                .contains(anchor));
        }
    }
}

#[test]
fn seeded_routed_turn_disallows_absent_and_duplicate_template_points() {
    let plan = contract::compile("component App\n  view\n    text \"Gate\"\n").unwrap();
    let runtime = transaction_template(include_str!("mutation.js"), false).unwrap();
    let plan = crate::plan::Plan::new(&plan);
    for visit in [false, true] {
        assert!(route_turn(&plan, runtime.clone(), visit, false).is_ok());
        for anchor in [
            "sync();gates();",
            "commitView();",
            "function commitView(){patch(r,prepared);}",
            "return {slots:read(),",
            "restore(saved.slots);",
        ] {
            for replacement in [String::new(), anchor.repeat(2)] {
                assert!(
                    route_turn(&plan, runtime.replace(anchor, &replacement), visit, false)
                        .unwrap_err()
                        .contains(anchor)
                );
            }
        }
    }
}

#[test]
fn seeded_window_turn_requires_the_draft_and_acceptance_points() {
    let compiled = contract::compile(
        "component App\n  state axis = \"density\"\n  action flip\n    setMode(axis, \"roomy\")\n  view\n    button \"Flip\" press=flip\n",
    )
    .unwrap();
    let plan = crate::plan::Plan::new(&compiled);
    let runtime = super::full_transaction();
    let wire = |template| crate::window_mode::turn(&plan, template, false);
    let installed = wire(runtime.clone()).unwrap();
    assert!(installed.contains("commitView();publishMode(mode);"));
    for anchor in [
        "/*mode.begin*/",
        "/*mode.body*/",
        "/*mode.accept*/",
        "/*mode.restore*/",
        "/*mode.refuse*/",
        "/*mode.publish*/",
    ] {
        assert_eq!(runtime.matches(anchor).count(), 1);
        for replacement in [String::new(), anchor.repeat(2)] {
            let seed = runtime.replacen(anchor, &replacement, 1);
            let reason = wire(seed).unwrap_err();
            assert!(reason.contains(anchor), "{reason}");
        }
    }
}
