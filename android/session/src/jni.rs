//! Support for the entry points instantiated by a product's shared library.
#[cfg(feature = "gestures")]
pub use crate::gestures::{haptic_wire_code, AndroidGestureSession};
use crate::handles::{Kind, Shell};
#[cfg(feature = "ibex-carrier")]
pub use crate::ibex_carrier::AndroidIbexWorker;
use crate::{app_create, App, BorrowedRange, Drain, Session};
pub use exact_core_engine::{edits, routes};
pub use exact_core_plan::Links;
#[cfg(feature = "ibex-carrier")]
pub use exact_engine_api::Reply as IbexReply;
#[cfg(feature = "gestures")]
pub use exact_motion::gesture::{
    EdgeDistances, GestureEventKind, GestureId, GestureProgramEvent, PointerPhase, PointerSample,
    ScrollAxes,
};
pub use exact_scene::Array;
#[cfg(target_os = "android")]
pub use exact_scene::ANDROID_CATALOGUE_FINGERPRINT;
pub use jni::errors::{Result, ThrowRuntimeExAndDefault};
pub use jni::objects::{JByteArray, JClass, JDoubleArray, JIntArray, JLongArray, JObject, JString};
use jni::objects::{JByteBuffer, JValue};
use jni::strings::JNIString;
pub use jni::sys::{jboolean, jbyteArray, jdouble, jint, jintArray, jlong, jobject, jobjectArray};
pub use jni::{jni_sig, jni_str, Env, EnvUnowned};
use std::io::Write;
use std::sync::Arc;

pub struct Application {
    pub app: Arc<App>,
    sessions: Vec<*mut Shell<Presentation>>,
}

pub struct Presentation {
    pub session: Session,
    pub drain: Option<Drain>,
}

pub fn create_app(
    env: &mut Env<'_>,
    bytes: JByteArray<'_>,
    files: JString<'_>,
    cache: JString<'_>,
) -> Result<jlong> {
    let bytes = env.convert_byte_array(&bytes)?;
    let files = files.try_to_string(env)?.into();
    let cache = cache.try_to_string(env)?.into();
    let app = reported(env, app_create(&bytes, files, cache))?;
    let state = Application {
        app,
        sessions: Vec::new(),
    };
    // Keep a few words per app for the process so late app calls never read freed memory.
    Ok(Box::into_raw(Shell::new(Kind::App, state)) as jlong)
}

/// # Safety
/// Supply zero or an issued address. Session addresses expire at app destroy.
pub unsafe fn app<'a>(raw: jlong) -> std::result::Result<&'a Shell<Application>, String> {
    unsafe { Shell::at(raw, Kind::App) }
}

/// # Safety
/// Supply zero or an issued address. Session addresses expire at app destroy.
pub unsafe fn session<'a>(raw: jlong) -> std::result::Result<&'a Shell<Presentation>, String> {
    unsafe { Shell::at(raw, Kind::Session) }
}

/// # Safety
/// Supply zero or an issued `IbexCarrier` handle on its creating thread.
#[cfg(feature = "ibex-carrier")]
pub unsafe fn ibex_carrier<'a>(
    raw: jlong,
) -> std::result::Result<&'a Shell<AndroidIbexWorker>, String> {
    unsafe { Shell::at(raw, Kind::IbexCarrier) }
}

#[cfg(feature = "ibex-carrier")]
pub fn ibex_shell(worker: AndroidIbexWorker) -> jlong {
    Box::into_raw(Shell::new(Kind::IbexCarrier, worker)) as jlong
}

/// # Safety
/// Supply zero or an issued `GestureSession` handle on its creating thread.
#[cfg(feature = "gestures")]
pub unsafe fn gesture_session<'a>(
    raw: jlong,
) -> std::result::Result<&'a Shell<AndroidGestureSession>, String> {
    unsafe { Shell::at(raw, Kind::GestureSession) }
}

#[cfg(feature = "gestures")]
pub fn gesture_shell(session: AndroidGestureSession) -> jlong {
    Box::into_raw(Shell::new(Kind::GestureSession, session)) as jlong
}

#[cfg(feature = "gestures")]
pub fn gesture_state_code(events: &[GestureProgramEvent]) -> jint {
    let mut code: jint = 0;
    for ev in events {
        match ev {
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Began,
                ..
            } => code = 1,
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Changed,
                ..
            }
            | GestureProgramEvent::Present { .. } => {
                if code == 0 {
                    code = 2;
                }
            }
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Ended,
                ..
            } => code = 3,
            GestureProgramEvent::Lifecycle {
                kind: GestureEventKind::Cancelled,
                ..
            } => code = 4,
            _ => {}
        }
    }
    code
}

impl Application {
    pub fn own(&mut self, session: Session) -> jlong {
        let state = Presentation {
            session,
            drain: None,
        };
        let shell = Box::into_raw(Shell::new(Kind::Session, state));
        self.sessions.push(shell);
        shell as jlong
    }
}

impl Drop for Application {
    fn drop(&mut self) {
        for shell in self.sessions.drain(..) {
            // App destruction expires every session address issued by this app.
            drop(unsafe { Box::from_raw(shell) });
        }
    }
}

pub fn reported<T>(env: &mut Env<'_>, result: std::result::Result<T, String>) -> Result<T> {
    result.map_err(|reason| {
        env.throw((
            jni_str!("java/lang/IllegalArgumentException"),
            JNIString::from(reason),
        ))
        .unwrap_err()
    })
}

pub fn wake(env: &mut Env<'_>, runnable: JObject<'_>) -> Result<impl Fn() + Send + Sync + 'static> {
    let vm = env.get_java_vm()?;
    let wake = env.new_global_ref(runnable)?;
    Ok(move || {
        if let Err(error) = vm.attach_current_thread(|env| {
            env.call_method(&wake, jni_str!("run"), jni_sig!("()V"), &[])
                .map(drop)
        }) {
            let _ = writeln!(std::io::stderr(), "Android session wake: {error}");
        }
    })
}

pub fn ticket(low: jlong, high: jlong) -> u128 {
    u128::from(low as u64) | (u128::from(high as u64) << 64)
}

/// # Safety
/// The host must release the view before the loan settles or its session closes.
pub unsafe fn scene_buffer(env: &mut Env<'_>, range: BorrowedRange<'_>) -> Result<jobject> {
    let direct = unsafe { env.new_direct_byte_buffer(range.address.cast_mut(), range.byte_len)? };
    read_only(env, &direct)
}

pub fn control_buffer(env: &mut Env<'_>, drain: &Drain) -> Result<jobject> {
    let bytes = drain.control_record();
    let length = reported(
        env,
        jint::try_from(bytes.len())
            .map_err(|_| "drain notifications before they exceed a direct buffer".into()),
    )?;
    let direct = env
        .call_static_method(
            jni_str!("java/nio/ByteBuffer"),
            jni_str!("allocateDirect"),
            jni_sig!("(I)Ljava/nio/ByteBuffer;"),
            &[JValue::Int(length)],
        )?
        .l()?;
    let direct = JByteBuffer::cast_local(env, direct)?;
    let address = env.get_direct_buffer_address(&direct)?;
    // The JVM owns this allocation and the read-only view keeps it alive.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), address, bytes.len()) };
    read_only(env, &direct)
}

fn read_only(env: &mut Env<'_>, direct: &JByteBuffer<'_>) -> Result<jobject> {
    let order = env
        .call_static_method(
            jni_str!("java/nio/ByteOrder"),
            jni_str!("nativeOrder"),
            jni_sig!("()Ljava/nio/ByteOrder;"),
            &[],
        )?
        .l()?;
    let view = env
        .call_method(
            direct,
            jni_str!("asReadOnlyBuffer"),
            jni_sig!("()Ljava/nio/ByteBuffer;"),
            &[],
        )?
        .l()?;
    env.call_method(
        &view,
        jni_str!("order"),
        jni_sig!("(Ljava/nio/ByteOrder;)Ljava/nio/ByteBuffer;"),
        &[JValue::Object(&order)],
    )?
    .l()
    .map(JObject::into_raw)
}

/// Validate and compute the flat 3-string-per-commit Java array length without truncation.
#[cfg(feature = "gestures")]
pub fn gesture_commit_array_len(commits: usize) -> std::result::Result<jint, String> {
    commits
        .checked_mul(3)
        .and_then(|n| jint::try_from(n).ok())
        .ok_or_else(|| "gesture commit array exceeds Java array bounds".into())
}

/// Export the Android JNI entry points from a product's cdylib.
/// Pass the product's build-selected `exact_core_plan::Links` value.
#[macro_export]
macro_rules! android_jni {
    ($links:expr) => {
        const EXACT_ANDROID_LINKS: $crate::jni::Links = $links;
        mod exact_android_exports {
            use super::EXACT_ANDROID_LINKS;
            use $crate::jni::*;
            use $crate::{
                session_acknowledge, session_create_product, session_drain, session_post_input,
                session_revision,
            };

            #[cfg(target_os = "android")]
            $crate::android_catalogue_jni!(ANDROID_CATALOGUE_FINGERPRINT);

            $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_appCreate(
                env, bytes: JByteArray<'frame>, files: JString<'frame>, cache: JString<'frame>
            ) -> jlong {
                create_app(env, bytes, files, cache)
            });

            // The host quiesces session calls before app destroy.
            $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_appDestroy(
                env, raw: jlong
            ) -> () {
                let app = reported(env, unsafe { app(raw) })?;
                reported(env, app.close())
            });

            $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_sessionCreate(
                env, raw: jlong, id: jlong, width: f32, height: f32, density: f32, font_scale: f32,
                palette: JIntArray<'frame>, runnable: JObject<'frame>
            ) -> jlong {
                let app = reported(env, unsafe { app(raw) })?;
                let mut app = reported(env, app.open())?;
                if runnable.is_null() || palette.len(env)? != 24 {
                    return reported(
                        env,
                        Err("supply a runnable wake and 24 palette colours".into()),
                    );
                }
                let mut colors = [0; 24];
                palette.get_region(env, 0, &mut colors)?;
                let wake = wake(env, runnable)?;
                let created = session_create_product::<
                    { edits(&EXACT_ANDROID_LINKS) },
                    { routes(&EXACT_ANDROID_LINKS) },
                    { EXACT_ANDROID_LINKS.selection() },
                >(
                    &app.app,
                    EXACT_ANDROID_LINKS,
                    id as u64,
                    width,
                    height,
                    density,
                    font_scale,
                    colors.map(|argb| argb as u32),
                    wake,
                );
                let created = reported(env, created)?;
                Ok(app.own(created))
            });

            $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_sessionDestroy(
                env, raw: jlong
            ) -> () {
                let shell = reported(env, unsafe { session(raw) })?;
                reported(env, shell.close())
            });

            $crate::android_jni!(@session Java_dev_exact_core_ExactJni_sessionDrain(state, env) -> jobject {
                if state.drain.is_none() {
                    state.drain = Some(reported(env, session_drain(&mut state.session))?);
                }
                let buffer = control_buffer(env, state.drain.as_ref().unwrap())?;
                state.drain = None;
                Ok(buffer)
            });

            // Index -1 borrows the header. Other indices are generated scene array IDs.
            $crate::android_jni!(@session Java_dev_exact_core_ExactJni_sessionRevisionRange(
                state, env, low: jlong, high: jlong, array: jint
            ) -> jobject {
                let view = reported(env, session_revision(&state.session, ticket(low, high)))?;
                let range = if array == -1 {
                    view.header()
                } else {
                    let array = Array::of(array as u32).ok_or("use a scene array id".into());
                    view.array(reported(env, array)?)
                };
                unsafe { scene_buffer(env, range) }
            });

            $crate::android_jni!(@session Java_dev_exact_core_ExactJni_sessionAcknowledge(
                state, env, low: jlong, high: jlong, revision: jlong, generation: jint,
                micros: jlong, ok: jboolean
            ) -> jlong {
                let micros = reported(
                    env,
                    u64::try_from(micros).map_err(|_| "supply a nonnegative apply duration".into()),
                )?;
                let posted = session_acknowledge(
                    &mut state.session,
                    ticket(low, high),
                    revision as u64,
                    generation as u32,
                    micros,
                    ok,
                );
                Ok(reported(env, posted)? as jlong)
            });

            $crate::android_jni!(@session Java_dev_exact_core_ExactJni_sessionPostInput(
                state, env, input: JByteArray<'frame>
            ) -> jlong {
                if input.len(env)? > 5 {
                    return reported(env, Err("send one Press or Back input record".into()));
                }
                let bytes = env.convert_byte_array(&input)?;
                Ok(reported(env, session_post_input(&mut state.session, &bytes))? as jlong)
            });

            $crate::__android_ibex_jni_entries!();
            $crate::__android_delivery_jni_entries!();
            $crate::__android_gesture_jni_entries!();
        }
    };
    (@session $name:ident($state:ident, $env:ident $(, $arg:ident: $ty:ty)*) -> $out:ty $body:block) => {
        $crate::android_jni!(@entry $name($env, raw: jlong $(, $arg: $ty)*) -> $out {
            let shell = reported($env, unsafe { session(raw) })?;
            #[allow(unused_mut)]
            let mut $state = reported($env, shell.open())?;
            $body
        });
    };
    (@entry $name:ident($env:ident $(, $arg:ident: $ty:ty)*) -> $out:ty $body:block) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "system" fn $name<'frame>(
            mut env: EnvUnowned<'frame>,
            _class: JClass<'frame>,
            $($arg: $ty),*
        ) -> $out {
            env.with_env(|$env| -> Result<_> { $body }).resolve::<ThrowRuntimeExAndDefault>()
        }
    };
}

#[cfg(feature = "ibex-carrier")]
#[macro_export]
#[doc(hidden)]
macro_rules! __android_ibex_jni_entries {
    () => {
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_ibexCarrierCreate(
            env, app_raw: jlong, ibc: JByteArray<'frame>
        ) -> jlong {
            let shell = reported(env, unsafe { app(app_raw) })?;
            let guard = reported(env, shell.open())?;
            let ibc = env.convert_byte_array(&ibc)?;
            let worker = reported(
                env,
                AndroidIbexWorker::start(&guard.app, ibc, Default::default()),
            )?;
            Ok(ibex_shell(worker))
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_ibexCarrierCall(
            env, raw: jlong, source: JString<'frame>, args: JByteArray<'frame>
        ) -> jbyteArray {
            let shell = reported(env, unsafe { ibex_carrier(raw) })?;
            let worker = reported(env, shell.open())?;
            match worker.call(source.try_to_string(env)?, env.convert_byte_array(&args)?) {
                IbexReply::Called(Ok(bytes)) => Ok(env.byte_array_from_slice(&bytes)?.into_raw()),
                IbexReply::Called(Err(err)) => reported(env, Err(err.message)),
                other => reported(env, Err(format!("unexpected ibex carrier reply: {other:?}"))),
            }
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_ibexCarrierDestroy(
            env, raw: jlong
        ) -> () {
            let shell = reported(env, unsafe { ibex_carrier(raw) })?;
            reported(env, shell.close())
        });
    };
}

#[cfg(not(feature = "ibex-carrier"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __android_ibex_jni_entries {
    () => {};
}

#[cfg(feature = "delivery")]
mod delivery_entries;
#[cfg(feature = "delivery")]
pub use delivery_entries::*;

#[cfg(not(feature = "delivery"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __android_delivery_jni_entries {
    () => {};
}

#[cfg(feature = "gestures")]
#[macro_export]
#[doc(hidden)]
macro_rules! __android_gesture_jni_entries {
    () => {
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureSessionCreate(
            _env, scaled_touch_slop: jdouble
        ) -> jlong {
            Ok(gesture_shell(AndroidGestureSession::new(scaled_touch_slop)))
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureSessionDestroy(
            env, raw: jlong
        ) -> () {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            reported(env, shell.close())
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureRegisterDsl(
            env, raw: jlong, node_id: jlong, dsl: JString<'frame>
        ) -> jint {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let dsl = dsl.try_to_string(env)?;
            let gid = reported(env, session.register_dsl_gesture_id(node_id as u64, &dsl))?;
            Ok(gid as jint)
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureScrollArbitration(
            env, raw: jlong, gesture_id: jint, scroller_axes: jint
        ) -> jint {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let session = reported(env, shell.open())?;
            let axes = match scroller_axes {
                1 => ScrollAxes::Horizontal,
                2 => ScrollAxes::Vertical,
                3 => ScrollAxes::Both,
                _ => ScrollAxes::None,
            };
            Ok(session.scroll_arbitration(GestureId(gesture_id as u32), axes) as jint)
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureStepPointer(
            env, raw: jlong, pointer_id: jint, phase: jint, x: jdouble, y: jdouble,
            time_s: jdouble, leading_edge: jdouble, trailing_edge: jdouble,
            hit_nodes: JLongArray<'frame>
        ) -> jint {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let phase = match phase {
                0 => PointerPhase::Down,
                1 => PointerPhase::Move,
                2 => PointerPhase::Up,
                4 => PointerPhase::LostCapture,
                _ => PointerPhase::Cancel,
            };
            let mut hit_raw = Vec::new();
            if !hit_nodes.is_null() {
                let len = hit_nodes.len(env)?;
                if len > 0 {
                    hit_raw.resize(len, 0i64);
                    hit_nodes.get_region(env, 0, &mut hit_raw)?;
                }
            }
            let hit_u64: Vec<u64> = hit_raw.into_iter().map(|n| n as u64).collect();
            let sample = PointerSample {
                edge: EdgeDistances {
                    leading: leading_edge,
                    trailing: trailing_edge,
                },
                ..PointerSample::new(pointer_id as u32, phase, x, y, time_s)
            };
            let events = reported(env, session.step_pointer(sample, &hit_u64))?;
            Ok(gesture_state_code(events))
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureAdvance(
            env, raw: jlong, now_s: jdouble
        ) -> jint {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let events = reported(env, session.advance(now_s))?;
            Ok(gesture_state_code(events))
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureNextDeadline(
            env, raw: jlong
        ) -> jdouble {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let session = reported(env, shell.open())?;
            Ok(session.next_deadline().unwrap_or(f64::NAN))
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureDetachNode(
            env, raw: jlong, node_id: jlong
        ) -> () {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            session.detach_node(node_id as u64);
            Ok(())
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureSampleTransform(
            env, raw: jlong, node_id: jlong, now_s: jdouble, out6: JDoubleArray<'frame>
        ) -> jboolean {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let (vals, active) = session.sample_transform(node_id as u64, now_s);
            if !out6.is_null() {
                let n = out6.len(env)?.min(vals.len());
                if n > 0 {
                    out6.set_region(env, 0, &vals[..n])?;
                }
            }
            Ok(active)
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureHandoffBounds(
            env, raw: jlong, node_id: jlong, out2: JDoubleArray<'frame>
        ) -> jboolean {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let session = reported(env, shell.open())?;
            let Some((lo, hi)) = session.handoff_bounds(node_id as u64) else {
                return Ok(false);
            };
            if !out2.is_null() && out2.len(env)? >= 2 {
                out2.set_region(env, 0, &[lo, hi])?;
            }
            Ok(true)
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureTakeHaptics(
            env, raw: jlong
        ) -> jintArray {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let cues = session.take_haptics();
            let codes: Vec<jint> = cues.into_iter().map(|c| haptic_wire_code(c.kind)).collect();
            let arr = env.new_int_array(codes.len())?;
            if !codes.is_empty() {
                arr.set_region(env, 0, &codes)?;
            }
            Ok(arr.into_raw())
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureTakeCommits(
            env, raw: jlong
        ) -> jobjectArray {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let commits = session.take_commits();
            let count = reported(env, gesture_commit_array_len(commits.len()))?;
            let cls = env.find_class(jni_str!("java/lang/String"))?;
            let empty = env.new_string("")?;
            let arr = env.new_object_array(count, &cls, &empty)?;
            env.delete_local_ref(cls);
            env.delete_local_ref(empty);
            for (i, c) in commits.into_iter().enumerate() {
                let s0 = env.new_string(c.node.to_string())?;
                let s1 = match env.new_string(c.wire_id().to_string()) {
                    Ok(s) => s,
                    Err(e) => {
                        env.delete_local_ref(s0);
                        return Err(e);
                    }
                };
                let s2 = match env.new_string(c.format_payload()) {
                    Ok(s) => s,
                    Err(e) => {
                        env.delete_local_ref(s0);
                        env.delete_local_ref(s1);
                        return Err(e);
                    }
                };
                let base = i * 3;
                let r0 = arr.set_element(env, base, &s0);
                let r1 = r0.and_then(|()| arr.set_element(env, base + 1, &s1));
                let r2 = r1.and_then(|()| arr.set_element(env, base + 2, &s2));
                env.delete_local_ref(s0);
                env.delete_local_ref(s1);
                env.delete_local_ref(s2);
                r2?;
            }
            Ok(arr.into_raw())
        });
        $crate::android_jni!(@entry Java_dev_exact_core_ExactJni_gestureObserveStyle(
            env, raw: jlong, node_id: jlong, prop_code: jint, x: jdouble, y: jdouble, now_s: jdouble
        ) -> jboolean {
            let shell = reported(env, unsafe { gesture_session(raw) })?;
            let mut session = reported(env, shell.open())?;
            let Some(prop) = (match prop_code {
                0 => Some(exact_motion::Property::Translate),
                1 => Some(exact_motion::Property::Scale),
                2 => Some(exact_motion::Property::Rotate),
                3 => Some(exact_motion::Property::Opacity),
                4 => Some(exact_motion::Property::Height),
                _ => None,
            }) else {
                return Ok(false);
            };
            Ok(session.observe_when_idle(
                node_id as u64,
                prop,
                exact_motion::Value::new(x, y),
                now_s,
            ))
        });
    };
}

#[cfg(not(feature = "gestures"))]
#[macro_export]
#[doc(hidden)]
macro_rules! __android_gesture_jni_entries {
    () => {};
}

#[cfg(test)]
mod tests;
