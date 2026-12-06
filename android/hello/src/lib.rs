#[cfg(target_os = "android")]
exact_android_session::android_jni!(include!(concat!(env!("OUT_DIR"), "/links.rs")));
