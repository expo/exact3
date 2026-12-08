//! The account sources a web build answers from `auth.web` (LLP 1172.009 E5).

const SOURCE: &str = include_str!("../tests/auth-cookie/app.contract");
const MANIFEST: &str = include_str!("../tests/auth-cookie/app.json");

fn compiled(manifest: &str) -> (tempfile::TempDir, exact_plan::Plan) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(temp.path().join("app.contract"), SOURCE).unwrap();
    std::fs::write(temp.path().join("app.json"), manifest).unwrap();
    let entry = temp.path().join("app.contract");
    let (plan, _) = contract::compile_path_mapped_with_omissions(&entry, false).unwrap();
    (temp, plan)
}

/// Each account source becomes a request to its `auth.web` path on the page's own origin; a
/// sign-in and a sign-out carry the header a cross-site form cannot send.
#[test]
fn lower_answers_each_account_source_from_auth_web() {
    let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    let (_temp, plan) = compiled(MANIFEST);
    let before = plan.fetches.len();
    let before_bytes = plan.encode();
    let mut overlay = crate::plan::WebOverlay::default();
    super::lower(&plan, &mut overlay, &manifest);
    assert_eq!(plan.encode(), before_bytes);
    let plan = overlay.effective(&plan).into_owned();
    assert_eq!(plan.fetches.len(), before + 3);
    let row = |name| {
        let f = plan.fetch_named(name).unwrap();
        let headers: Vec<_> = plan.fetch_parts(f.headers).collect();
        (plan.str(f.method), plan.str(f.url), headers)
    };
    assert_eq!(row("exactAccount"), ("GET", "/auth/session", vec![]));
    assert_eq!(
        row("exactSignIn"),
        (
            "POST",
            "/auth/sign-in",
            vec![("X-Exact-Account", "exactSignIn")]
        )
    );
    assert_eq!(
        row("exactSignOut"),
        (
            "POST",
            "/auth/sign-out",
            vec![("X-Exact-Account", "exactSignOut")]
        )
    );
    // Lowered twice, the plan keeps one row per source.
    let once = plan.clone();
    let mut second = crate::plan::WebOverlay::default();
    super::lower(&plan, &mut second, &manifest);
    assert!(second.is_empty());
    assert_eq!(second.effective(&plan).as_ref(), &once);
}

/// A manifest without `auth.web`, or a plan that names no account source, is left as it was.
#[test]
fn lower_leaves_other_plans_and_manifests_unchanged() {
    let mut native: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    native["auth"].as_object_mut().unwrap().remove("web");
    let (_temp, plan) = compiled(MANIFEST);
    let mut overlay = crate::plan::WebOverlay::default();
    super::lower(&plan, &mut overlay, &native);
    assert!(overlay.is_empty());
    let plain = contract::compile("component App\n  view\n    text \"Hello\"\n").unwrap();
    let mut plain_overlay = crate::plan::WebOverlay::default();
    super::lower(
        &plain,
        &mut plain_overlay,
        &serde_json::from_str(MANIFEST).unwrap(),
    );
    assert!(plain_overlay.is_empty());
}
