//! Opt-in Android `cdylib` exporting `Java_dev_exact_sdui_ExactSduiBridge_native*` (`P9`).
//! Linked only into Android apps declaring `<remote-surface>` or `<widget-surface>`;
//! `hello_android.so` links zero bytes of SDUI host code.

#[cfg(target_os = "android")]
exact_sdui_host::android_sdui_jni!();
