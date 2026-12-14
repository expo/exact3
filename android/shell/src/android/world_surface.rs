//! JNI bridge for `dev/exact/shell/ExactWorldSurface`, embedding a Vulkan
//! `SurfaceView` inside an existing Android Activity alongside a Contract HUD
//! (`LLP 1221.000` D4.3). Reuses the shared surface/lifecycle/input adapters
//! from `android.rs` and registers the world-only callbacks here.

use super::{Activity, Boot, Product};
use crate::post::{
    HapticCue, HapticInbox, OsTextCallbacks, PostInbox, PostStatus, RecordSink, MAX_PENDING_HAPTICS,
};
use crate::status::report_to;
use crate::thermal::{start_frame, Thermal};
use crate::{LaunchClock, ShellCrossing};
use jni::errors::{Result, ThrowRuntimeExAndDefault};
use jni::objects::{JByteArray, JClass, JFloatArray, JObject, JString, JValue};
use jni::sys::{jboolean, jbyte, jint, jlong};
use jni::{jni_sig, jni_str, Env, EnvUnowned, JavaVM, NativeMethod};
use ndk::asset::AssetManager;
use ndk_sys::AAssetManager_fromJava;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

fn haptics_available_to(env: &Env<'_>, host: &JObject<'_>) -> Result<Arc<dyn Fn() + Send + Sync>> {
    let vm = env.get_java_vm()?;
    let host = env.new_weak_ref(host)?;
    Ok(Arc::new(move || {
        let _ = vm.attach_current_thread_for_scope(|env| -> Result<()> {
            let Some(host) = host.upgrade_local(env)? else {
                return Ok(());
            };
            env.call_method(
                &host,
                jni_str!("onNativeHapticsAvailable"),
                jni_sig!("()V"),
                &[],
            )?;
            Ok(())
        });
    }))
}

fn os_text_to(env: &Env<'_>, host: &JObject<'_>) -> Result<OsTextCallbacks> {
    let vm_shape = env.get_java_vm()?;
    let host_shape = env.new_weak_ref(host)?;
    let shape_line: crate::post::ShapeLineFn =
        Arc::new(move |text: &str, size_px: f32, bold: bool| {
            vm_shape
                .attach_current_thread_for_scope(|env| -> Result<Option<Vec<u8>>> {
                    let Some(host) = host_shape.upgrade_local(env)? else {
                        return Ok(None);
                    };
                    let jtext = env.new_string(text)?;
                    let ret = env.call_method(
                        &host,
                        jni_str!("onNativeShapeLine"),
                        jni_sig!("(Ljava/lang/String;FZ)[B"),
                        &[
                            JValue::Object(&jtext.into()),
                            JValue::Float(size_px),
                            JValue::Bool(bold),
                        ],
                    )?;
                    let obj = ret.l()?;
                    if obj.is_null() {
                        return Ok(None);
                    }
                    let arr = JByteArray::cast_local(env, obj)?;
                    Ok(Some(env.convert_byte_array(&arr)?))
                })
                .ok()
                .flatten()
        });

    let vm_rast = env.get_java_vm()?;
    let host_rast = env.new_weak_ref(host)?;
    let rasterize_glyph: crate::post::RasterizeGlyphFn =
        Arc::new(move |face_index: u32, gid: u16, size_px: f32| {
            vm_rast
                .attach_current_thread_for_scope(|env| -> Result<Option<Vec<u8>>> {
                    let Some(host) = host_rast.upgrade_local(env)? else {
                        return Ok(None);
                    };
                    let ret = env.call_method(
                        &host,
                        jni_str!("onNativeRasterizeGlyph"),
                        jni_sig!("(IIF)[B"),
                        &[
                            JValue::Int(face_index as jint),
                            JValue::Int(i32::from(gid)),
                            JValue::Float(size_px),
                        ],
                    )?;
                    let obj = ret.l()?;
                    if obj.is_null() {
                        return Ok(None);
                    }
                    let arr = JByteArray::cast_local(env, obj)?;
                    Ok(Some(env.convert_byte_array(&arr)?))
                })
                .ok()
                .flatten()
        });

    Ok(OsTextCallbacks {
        shape_line,
        rasterize_glyph,
    })
}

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
        let haptics_notify = haptics_available_to(env, &host)?;
        let os_text = os_text_to(env, &host)?;
        let report = report_to(env, host)?;
        let clock = LaunchClock::for_activity();
        let posts = PostInbox::new();
        let boot_posts = posts.clone();
        let haptics = HapticInbox::with_notify(haptics_notify);
        let boot_haptics = haptics.clone();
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
                haptics: Some(boot_haptics),
                os_text: Some(os_text),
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
                haptics,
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

#[allow(non_snake_case)]
unsafe extern "system" fn world_take_haptics<'local>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    handle: jlong,
    kinds: JByteArray<'local>,
    intensities: JFloatArray<'local>,
    sharpnesses: JFloatArray<'local>,
) -> jint {
    env.with_env(|env| -> Result<jint> {
        if handle == 0 || kinds.is_null() || intensities.is_null() || sharpnesses.is_null() {
            return Ok(0);
        }
        let cap = kinds
            .len(env)?
            .min(intensities.len(env)?)
            .min(sharpnesses.len(env)?)
            .min(MAX_PENDING_HAPTICS);
        if cap == 0 {
            return Ok(0);
        }
        let activity = unsafe { &*(handle as *const Activity) };
        let mut drained: Vec<HapticCue> = Vec::with_capacity(cap);
        let n = activity.haptics.drain_into(&mut drained, cap);
        if n == 0 {
            return Ok(0);
        }
        let kind_buf: Vec<jbyte> = drained.iter().map(|c| c.kind as jbyte).collect();
        let intensity_buf: Vec<f32> = drained.iter().map(|c| c.intensity).collect();
        let sharpness_buf: Vec<f32> = drained.iter().map(|c| c.sharpness).collect();
        kinds.set_region(env, 0, &kind_buf)?;
        intensities.set_region(env, 0, &intensity_buf)?;
        sharpnesses.set_region(env, 0, &sharpness_buf)?;
        Ok(n as jint)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[allow(non_snake_case)]
unsafe extern "system" fn world_key<'local, P: Product>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    handle: jlong,
    event: JObject<'local>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean> {
        if handle == 0 || event.is_null() {
            return Ok(false);
        }
        let activity = unsafe { &mut *(handle as *mut Activity) };
        crate::events::world_key(env, &event, P::claims_key, |input| {
            activity.surface.main.input(input)
        })
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[allow(non_snake_case)]
unsafe extern "system" fn world_generic_motion<'local>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    handle: jlong,
    event: JObject<'local>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean> {
        if handle == 0 || event.is_null() {
            return Ok(false);
        }
        let activity = unsafe { &mut *(handle as *mut Activity) };
        crate::events::world_generic_motion(env, &event, |input| activity.surface.main.input(input))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

entry!(world_pad_removed(_env, activity, device: jint) -> () {
    activity.surface.main.input(crate::Input::PadRemoved {
        device,
        at_ns: crate::monotonic_ns(),
    });
    Ok(())
});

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
            NativeMethod::from_raw_parts(
                jni_str!("nativeTakeHaptics"),
                jni_str!("(J[B[F[F)I"),
                world_take_haptics as *mut c_void,
            ),
            NativeMethod::from_raw_parts(
                jni_str!("nativeKey"),
                jni_str!("(JLandroid/view/KeyEvent;)Z"),
                world_key::<P> as *mut c_void,
            ),
            NativeMethod::from_raw_parts(
                jni_str!("nativePadRemoved"),
                jni_str!("(JI)V"),
                world_pad_removed as *mut c_void,
            ),
            NativeMethod::from_raw_parts(
                jni_str!("nativeGenericMotion"),
                jni_str!("(JLandroid/view/MotionEvent;)Z"),
                world_generic_motion as *mut c_void,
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
