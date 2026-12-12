use super::entitle_simulator_native_views;
use std::path::Path;

#[test]
fn simulator_native_views_embed_keychain_entitlements_without_account_origin() {
    if !Path::new("/usr/bin/derq").exists() {
        eprintln!("skipped: /usr/bin/derq not present on this host");
        return;
    }
    let out = tempfile::tempdir().unwrap();
    let bundle = out.path().join("Hello.app");
    let mut args = Vec::new();
    entitle_simulator_native_views(&mut args, &bundle, "org.exact.native", true, true, false)
        .unwrap();
    assert!(args.iter().any(|a| a == "__entitlements"), "{args:?}");
    assert!(args.iter().any(|a| a == "__ents_der"), "{args:?}");
    assert!(out.path().join("Keychain.entitlements").is_file());
    assert!(out.path().join("Keychain.entitlements.der").is_file());
}

#[test]
fn native_view_entitlements_skip_non_native_device_and_account_origin_builds() {
    let out = tempfile::tempdir().unwrap();
    let bundle = out.path().join("Hello.app");
    for (simulator, native_views, has_account_origin) in [
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        let mut args = Vec::new();
        entitle_simulator_native_views(
            &mut args,
            &bundle,
            "org.exact.native",
            simulator,
            native_views,
            has_account_origin,
        )
        .unwrap();
        assert!(
            args.is_empty(),
            "expected no entitlement args for sim={simulator} nv={native_views} acct={has_account_origin}: {args:?}"
        );
    }
    assert!(!out.path().join("Keychain.entitlements").exists());
}
