#[cfg(target_os = "android")]
exact_android_session::android_jni!(exact_core_plan::Links {
    routes: None,
    data: None,
    fetches: None,
    ..exact_core_link::DYNAMIC
});
