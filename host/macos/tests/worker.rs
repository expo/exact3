use exact_macos::{
    build::{compile_app_plan, emit_links, select_for_plan},
    MacosAppConfig,
};
use std::path::Path;

#[test]
fn worker_mail_links_have_one_owner_and_no_direct_session_borrows() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mail");
    let (plan, _) = compile_app_plan(&app).unwrap();
    let opt = MacosAppConfig::load(&app).unwrap();
    let direct = MacosAppConfig::parse_json(
        r#"{"host":{"macos":{"store":true,"workerEngine":false}}}"#,
        "Mail",
    )
    .unwrap();
    let (_, swift) = emit_links(&select_for_plan(&plan, &opt, true));
    for hook in [
        "exact_worker_create_styled_ctx_inputs",
        "exact_worker_mac_calls_pump",
        "exact_worker_identifiers",
        "exact_worker_native",
        "exact_worker_submit",
        "exact_worker_scrolled",
        "exact_worker_acknowledge",
        "WorkerSessionHost.attach",
    ] {
        assert!(swift.contains(hook), "missing {hook}");
    }
    assert!(
        !swift.contains("exact_clock_shown_"),
        "mixed worker and direct session pointers"
    );
    for other in [
        select_for_plan(&plan, &opt, false),
        select_for_plan(&plan, &direct, true),
    ] {
        assert!(!emit_links(&other).1.contains("exact_worker_"));
    }
    let mut script = opt.clone();
    script.store = false;
    let scripted = select_for_plan(&plan, &script, true);
    assert!(scripted.archive_plan.ibex_carrier && scripted.worker_engine);
    let (header, links) = emit_links(&scripted);
    assert!(links.contains("macDeliveryIbc"));
    assert!(links.contains("exact_worker_mac_calls_pump"));
    assert!(!header.contains("exact_mac_calls_pump("));
    let (_, args) = exact_macos::build::preview_recipe_args(&plan, &script, true).unwrap();
    assert!(args.iter().any(|arg| arg.contains("ibex-carrier")));
    assert!(args.iter().any(|arg| arg.contains("exact_mac_calls")));
    script.worker_engine = false;
    let fallback = select_for_plan(&plan, &script, true);
    assert!(fallback.archive_plan.ibex_carrier && !fallback.worker_engine);
    let (header, links) = emit_links(&fallback);
    assert!(header.contains("exact_mac_calls_pump(") && !links.contains("exact_worker_"));
    assert!(
        MacosAppConfig::parse_json(r#"{"host":{"macos":{"workerEngine":"yes"}}}"#, "Mail").is_err()
    );
    let hello = contract::compile("component App:\n  view:\n    text \"Hello\"\n").unwrap();
    assert!(!emit_links(&select_for_plan(&hello, &opt, true))
        .1
        .contains("exact_worker_"));
}

#[test]
fn only_virtualized_local_lists_select_the_worker_without_a_store() {
    let source = r#"component App
  state rows = range(80)
  view
    column width="100%" height="100%"
      list virtualized=true width="100%" height=200
        for i in rows key=`r${i}`
          row width="100%" height=40
            text `Row ${i}`
"#;
    let opt = MacosAppConfig::defaults_for("LocalList");
    let plan = contract::compile(source).unwrap();
    let selected = select_for_plan(&plan, &opt, true);
    assert!(selected.worker_engine);
    let (_, links) = emit_links(&selected);
    assert!(links.contains("exact_worker_scrolled"));
    assert!(!links.contains("exact_worker_mac_calls_pump"));
    let (_, args) = exact_macos::build::preview_recipe_args(&plan, &opt, true).unwrap();
    assert!(!args
        .iter()
        .any(|a| a.contains("exact_mac_calls") || a.contains("ibex-carrier")));
    let ordinary = contract::compile(&source.replace("virtualized=true ", "")).unwrap();
    assert!(!select_for_plan(&ordinary, &opt, true).worker_engine);
}
