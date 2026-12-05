use crate::Result;

/// Opt-in Android MainActivity hook requirements for one reached `@exact/*` package (LLP 1210.005 D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AndroidModuleHook {
    pub package_id: &'static str,
    pub adapters: &'static [&'static str],
    pub needs_activity_result: bool,
    pub needs_permission_result: bool,
    pub needs_new_intent: bool,
    pub permissions: &'static [&'static str],
}

const A: u8 = 1;
const P: u8 = 2;
const N: u8 = 4;

macro_rules! hook {
    ($pkg:literal, $cls:literal $(+ $sub:literal)?, $f:expr $(, $perm:literal)*) => {
        hook!(@build $pkg, [concat!("dev.exact.modules.", $cls, "Module") $(, concat!("dev.exact.modules.", $cls, "Module.", $sub))?], $f, [$(concat!("android.permission.", $perm)),*])
    };
    (@raw $pkg:literal, $cls:literal, $f:expr $(, $perm:literal)*) => {
        hook!(@build $pkg, [concat!("dev.exact.modules.", $cls, "Module")], $f, [$($perm),*])
    };
    (@build $pkg:literal, [$($a:expr),+], $f:expr, [$($p:expr),*]) => {
        AndroidModuleHook {
            package_id: concat!("@exact/", $pkg),
            adapters: &[$($a),+],
            needs_activity_result: ($f & A) != 0,
            needs_permission_result: ($f & P) != 0,
            needs_new_intent: ($f & N) != 0,
            permissions: &[$($p),*],
        }
    };
}

const REGISTRY: &[AndroidModuleHook] = &[
    hook!("auth-session", "authsession.AuthSession", A | N),
    hook!("local-auth", "localauth.LocalAuth", 0, "USE_BIOMETRIC"),
    hook!(
        "photos",
        "photos.Photos" + "LibraryAdapter",
        A | P,
        "READ_MEDIA_IMAGES",
        "READ_MEDIA_VIDEO"
    ),
    hook!(
        "notifications",
        "notifications.Notifications" + "PushAdapter",
        P | N,
        "POST_NOTIFICATIONS"
    ),
    hook!("haptics", "haptics.Haptics", 0, "VIBRATE"),
    hook!("clipboard", "clipboard.Clipboard", 0),
    hook!("device", "device.Device", 0, "ACCESS_NETWORK_STATE"),
    hook!("keyboard", "keyboard.Keyboard", 0),
    hook!("in-app-browser", "inappbrowser.InAppBrowser", A),
    hook!(
        "webview",
        "webview.Webview" + "PartitionedAdapter",
        0,
        "INTERNET"
    ),
    hook!(
        "location",
        "location.Location" + "GeofencingAdapter",
        P,
        "ACCESS_FINE_LOCATION",
        "ACCESS_COARSE_LOCATION"
    ),
    hook!("audio", "audio.Audio", 0),
    hook!(
        "background",
        "background.Background" + "TransferAdapter",
        0,
        "INTERNET",
        "ACCESS_NETWORK_STATE"
    ),
    hook!(@raw "purchases", "purchases.Purchases", A, "com.android.vending.BILLING"),
    hook!("sign-in", "signin.SignIn" + "GoogleAdapter", A | N),
    hook!("store-update", "storeupdate.StoreUpdate", A),
];

/// Resolves opt-in Android Activity hooks strictly for the packages reached by an app (P9, P13).
pub fn hooks_for_packages(packages: &[&str]) -> Result<Vec<AndroidModuleHook>> {
    let mut resolved: Vec<AndroidModuleHook> = Vec::with_capacity(packages.len());
    for &pkg in packages {
        let hook = REGISTRY
            .iter()
            .copied()
            .find(|row| row.package_id == pkg)
            .ok_or_else(|| format!("unknown Android native module package {pkg:?}"))?;
        if !resolved.iter().any(|h| h.package_id == hook.package_id) {
            resolved.push(hook);
        }
    }
    Ok(resolved)
}
