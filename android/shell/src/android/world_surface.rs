//! JNI bridge for `dev/exact/shell/ExactWorldSurface`, embedding a Vulkan
//! `SurfaceView` inside an existing Android Activity alongside a Contract HUD
//! (`LLP 1221.000` D4.3). Reuses the shared surface/lifecycle/input adapters
//! from `android.rs` and adds only `nativeOpen` (with `onNativeRecord`) and
//! `nativePostMessage`.

use super::{Activity, Boot, Product};
use crate::post::{PostInbox, PostStatus, RecordSink};
use crate::status::report_to;
use crate::thermal::{start_frame, Thermal};
use crate::{LaunchClock, ShellCrossing};
use jni::errors::{Result, ThrowRuntimeExAndDefault};
use jni::objects::{JClass, JObject, JString, JValue};
use jni::sys::{jint, jlong};
use jni::{jni_sig, jni_str, Env, EnvUnowned, JavaVM, NativeMethod};
use ndk::asset::AssetManager;
use ndk_sys::AAssetManager_fromJava;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

fn record_to(env: &Env<'_>, host: &JObject<'_>) -> Result<RecordSink> {
    let vm = env.get_java_vm()?;
    let host = env.new_weak_ref(host)?;
    Ok(Arc::new(move |json: &str| {
        let _ = vm.attach_current_thread_for_scope(|env| -> Result<()> {
            let Some(host) = host.upgrade_local(env)? else {
                return Ok(());
            };
            let text = env.new_string(json)?;
            env.call_method(
                &host,
                jni_str!("onNativeRecord"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&text.into())],
            )?;
            Ok(())
        });
    }))
}

#[allow(non_snake_case)]
unsafe extern "system" fn world_open<'local, P: Product>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    host: JObject<'local>,
    game: JString<'local>,
    assets: JObject<'local>,
    files: JString<'local>,
) -> jlong {
    env.with_env(|env| -> Result<jlong> {
        let record = record_to(env, &host)?;
        let report = report_to(env, host)?;
        let clock = LaunchClock::for_activity();
        let posts = PostInbox::new();
        let boot_posts = posts.clone();
        let (main, frame) = ShellCrossing::new().split();
        let game = (!game.is_null())
            .then(|| game.try_to_string(env))
            .transpose()?;
        let files_dir = files.try_to_string(env)?.into();
        let asset_ref = env.new_global_ref(&assets)?;
        let raw = unsafe { AAssetManager_fromJava(env.get_raw().cast(), assets.as_raw().cast()) };
        let mounted = Thermal::open(main, clock, report, |report| {
            let ptr = NonNull::new(raw).ok_or("Supply the Activity's AssetManager.")?;
            let boot = Boot {
                game,
                files_dir,
                assets: unsafe { AssetManager::from_ptr(ptr) },
                _java: asset_ref,
                clock,
                report: report.clone(),
                posts: boot_posts,
                record: Some(record),
            };
            let (start, _) = start_frame(frame, move |frame| P::run(boot, frame), report)?;
            Ok(start)
        });
        Ok(mounted.map_or(0, |(surface, thermal)| {
            Box::into_raw(Box::new(Activity {
                surface,
                clock,
                thermal: Some(thermal),
                posts,
            })) as jlong
        }))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[allow(non_snake_case)]
unsafe extern "system" fn world_post_message<'local>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    handle: jlong,
    text: JString<'local>,
) -> jint {
    env.with_env(|env| -> Result<jint> {
        if handle == 0 {
            return Ok(PostStatus::Closed as jint);
        }
        if text.is_null() {
            return Ok(PostStatus::Oversized as jint);
        }
        let activity = unsafe { &*(handle as *const Activity) };
        let body = text.try_to_string(env)?;
        let (_, input_ns) = activity.clock.stamps();
        Ok(activity.posts.try_push(input_ns, body.into_boxed_str()) as jint)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

pub(super) unsafe fn register_world_surface<P: Product>(
    vm: &JavaVM,
    shared: &[NativeMethod<'_>],
) -> bool {
    let extra = unsafe {
        [
            NativeMethod::from_raw_parts(
                jni_str!("nativeOpen"),
                jni_str!(
                    "(Ldev/exact/shell/ExactWorldSurface;Ljava/lang/String;Landroid/content/res/AssetManager;Ljava/lang/String;)J"
                ),
                world_open::<P> as *mut c_void,
            ),
            NativeMethod::from_raw_parts(
                jni_str!("nativePostMessage"),
                jni_str!("(JLjava/lang/String;)I"),
                world_post_message as *mut c_void,
            ),
        ]
    };
    let ok = vm.attach_current_thread_for_scope(|env| -> Result<()> {
        match env.find_class(jni_str!("dev/exact/shell/ExactWorldSurface")) {
            Ok(class) => unsafe {
                env.register_native_methods(&class, &shared[2..])?;
                env.register_native_methods(&class, &extra)
            },
            Err(err) => {
                env.exception_clear();
                Err(err)
            }
        }
    });
    ok.is_ok()
}
