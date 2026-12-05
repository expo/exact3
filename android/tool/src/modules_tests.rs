use crate::modules::hooks_for_packages;
use crate::{render_main_activity, render_manifest, Product};

fn assert_zero_module_hooks(source: &str) -> Result<(), String> {
    for forbidden in [
        "ExactModules",
        "exactModules",
        "onActivityResult",
        "onRequestPermissionsResult",
        "onNewIntent",
        "onResume",
        "onPause",
        "onDestroy",
    ] {
        if source.contains(forbidden) {
            return Err(format!("hello MainActivity leaked module hook {forbidden}"));
        }
    }
    Ok(())
}

#[test]
fn hello_emits_zero_module_hooks_and_zero_permissions() {
    let java = render_main_activity(
        Product::Hello.package(),
        r#"System.loadLibrary("hello_android");"#,
        &[],
    );
    assert_zero_module_hooks(&java).unwrap();
    assert_eq!(java.lines().count(), 7);
    let manifest = render_manifest(Product::Hello.package(), &[]);
    assert!(!manifest.contains("uses-permission"));
}

#[test]
fn seeded_hello_module_hook_leak_is_refused() {
    let hooks = hooks_for_packages(&["@exact/haptics"]).unwrap();
    let leaky = render_main_activity(
        Product::Hello.package(),
        r#"System.loadLibrary("hello_android");"#,
        &hooks,
    );
    let err = assert_zero_module_hooks(&leaky).unwrap_err();
    assert!(err.contains("ExactModules"), "{err}");
}

#[test]
fn haptics_only_links_zero_photos_or_activity_result_hooks() {
    let hooks = hooks_for_packages(&["@exact/haptics"]).unwrap();
    let java = render_main_activity("com.exact.notes", r#"System.loadLibrary("notes");"#, &hooks);
    assert!(java.contains("dev.exact.modules.haptics.HapticsModule"));
    assert!(java.contains("exactModules.handleResume()"));
    assert!(java.contains("exactModules.handlePause()"));
    assert!(java.contains("exactModules.destroy()"));
    assert!(!java.contains("PhotosModule"));
    assert!(!java.contains("NotificationsModule"));
    assert!(!java.contains("onActivityResult"));
    assert!(!java.contains("onRequestPermissionsResult"));
    assert!(!java.contains("onNewIntent"));

    let manifest = render_manifest("com.exact.notes", &hooks);
    assert!(manifest.contains("android.permission.VIBRATE"));
    assert!(!manifest.contains("POST_NOTIFICATIONS"));
}

#[test]
fn wave_a_activity_emits_opt_in_dispatch_hooks_for_reached_packages() {
    let hooks = hooks_for_packages(&[
        "@exact/auth-session",
        "@exact/photos",
        "@exact/notifications",
    ])
    .unwrap();
    let java = render_main_activity("com.exact.notes", r#"System.loadLibrary("notes");"#, &hooks);
    assert!(java.contains("dev.exact.modules.authsession.AuthSessionModule"));
    assert!(java.contains("dev.exact.modules.photos.PhotosModule"));
    assert!(java.contains("dev.exact.modules.photos.PhotosModule.LibraryAdapter"));
    assert!(java.contains("dev.exact.modules.notifications.NotificationsModule"));
    assert!(java.contains("dev.exact.modules.notifications.NotificationsModule.PushAdapter"));
    assert!(java.contains("onActivityResult"));
    assert!(java.contains("onRequestPermissionsResult"));
    assert!(java.contains("onNewIntent"));
    assert!(!java.contains("ClipboardModule"));
    assert!(!java.contains("HapticsModule"));

    let manifest = render_manifest("com.exact.notes", &hooks);
    assert!(manifest.contains("android.permission.POST_NOTIFICATIONS"));
    assert!(manifest.contains("android.permission.READ_MEDIA_IMAGES"));
    assert!(!manifest.contains("android.permission.VIBRATE"));
}

#[test]
fn wave_b_activity_emits_opt_in_dispatch_hooks_for_reached_packages() {
    let hooks = hooks_for_packages(&[
        "@exact/device",
        "@exact/location",
        "@exact/purchases",
        "@exact/sign-in",
    ])
    .unwrap();
    let java = render_main_activity("com.exact.shop", r#"System.loadLibrary("shop");"#, &hooks);
    assert!(java.contains("dev.exact.modules.device.DeviceModule"));
    assert!(java.contains("dev.exact.modules.location.LocationModule"));
    assert!(java.contains("dev.exact.modules.location.LocationModule.GeofencingAdapter"));
    assert!(java.contains("dev.exact.modules.purchases.PurchasesModule"));
    assert!(java.contains("dev.exact.modules.signin.SignInModule"));
    assert!(java.contains("dev.exact.modules.signin.SignInModule.GoogleAdapter"));
    assert!(java.contains("onActivityResult"));
    assert!(java.contains("onRequestPermissionsResult"));
    assert!(java.contains("onNewIntent"));
    assert!(!java.contains("AudioModule"));
    assert!(!java.contains("KeyboardModule"));

    let manifest = render_manifest("com.exact.shop", &hooks);
    assert!(manifest.contains("android.permission.ACCESS_NETWORK_STATE"));
    assert!(manifest.contains("android.permission.ACCESS_FINE_LOCATION"));
    assert!(manifest.contains("com.android.vending.BILLING"));
    assert!(!manifest.contains("POST_NOTIFICATIONS"));
}

#[test]
fn unknown_module_package_is_refused() {
    let err = hooks_for_packages(&["@exact/not-a-package"]).unwrap_err();
    assert!(err.contains("unknown Android native module package"));
}
