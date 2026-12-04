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

const WAVE_A: &[(&str, &[&str], [bool; 3], &[&str])] = &[
    (
        "@exact/auth-session",
        &["dev.exact.modules.authsession.AuthSessionModule"],
        [true, false, true],
        &[],
    ),
    (
        "@exact/local-auth",
        &["dev.exact.modules.localauth.LocalAuthModule"],
        [false, false, false],
        &["android.permission.USE_BIOMETRIC"],
    ),
    (
        "@exact/photos",
        &[
            "dev.exact.modules.photos.PhotosModule",
            "dev.exact.modules.photos.PhotosModule.LibraryAdapter",
        ],
        [true, true, false],
        &[
            "android.permission.READ_MEDIA_IMAGES",
            "android.permission.READ_MEDIA_VIDEO",
        ],
    ),
    (
        "@exact/notifications",
        &[
            "dev.exact.modules.notifications.NotificationsModule",
            "dev.exact.modules.notifications.NotificationsModule.PushAdapter",
        ],
        [false, true, true],
        &["android.permission.POST_NOTIFICATIONS"],
    ),
    (
        "@exact/haptics",
        &["dev.exact.modules.haptics.HapticsModule"],
        [false, false, false],
        &["android.permission.VIBRATE"],
    ),
    (
        "@exact/clipboard",
        &["dev.exact.modules.clipboard.ClipboardModule"],
        [false, false, false],
        &[],
    ),
];

/// Resolves opt-in Android Activity hooks strictly for the packages reached by an app (P9, P13).
pub fn hooks_for_packages(packages: &[&str]) -> Result<Vec<AndroidModuleHook>> {
    let mut resolved = Vec::with_capacity(packages.len());
    for &pkg in packages {
        let (package_id, adapters, flags, permissions) = WAVE_A
            .iter()
            .copied()
            .find(|row| row.0 == pkg)
            .ok_or_else(|| format!("unknown Android native module package {pkg:?}"))?;
        if !resolved
            .iter()
            .any(|h: &AndroidModuleHook| h.package_id == package_id)
        {
            resolved.push(AndroidModuleHook {
                package_id,
                adapters,
                needs_activity_result: flags[0],
                needs_permission_result: flags[1],
                needs_new_intent: flags[2],
                permissions,
            });
        }
    }
    Ok(resolved)
}
