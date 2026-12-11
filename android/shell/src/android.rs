//! Android Activity adapter. Each product supplies its own frame thread.
use crate::boundary::{
    boundary,
    handlers::{extent_entry, fingerprint, Surface},
};
use crate::post::{HapticInbox, OsTextCallbacks, PostInbox, RecordSink};
use crate::status::report_to;
use crate::thermal::{start_frame, Thermal};
use crate::view_reports::insets_entry;
use crate::LaunchClock;
use crate::{events, *};
use jni::errors::{Result, ThrowRuntimeExAndDefault};
use jni::objects::{Global, JClass, JObject, JString};
use jni::strings::JNIStr;
use jni::sys::{jboolean, jint, jlong};
use jni::{jni_str, EnvUnowned, JavaVM, NativeMethod};
use ndk::asset::AssetManager;
use ndk_sys::AAssetManager_fromJava;
use std::ffi::{c_void, CStr};
use std::path::PathBuf;
use std::ptr::NonNull;

pub use crate::boundary::handlers::LaunchStatus;
pub use jni::sys::JavaVM as RawJavaVm;

pub use ndk::native_window::NativeWindow;

pub struct Boot {
    pub game: Option<String>,
    assets: AssetManager,
    _java: Global<JObject<'static>>,
    pub files_dir: PathBuf,
    /// The Activity's launch sample, which its frame host's wall time uses.
    pub clock: LaunchClock,
    /// Report the first ready frame with Ok, or a terminal failure with Err.
    /// The callback posts to this Activity's main thread.
    pub report: LaunchStatus,
    /// Optional inbound text command inbox (embedded Contract HUD hosting).
    pub posts: PostInbox,
    /// Optional callback for newer HUD JSON records (embedded Contract HUD hosting).
    pub record: Option<RecordSink>,
    /// Optional bounded haptic queue drained by `ExactWorldSurface` (`LLP 1226.002 D3`).
    pub haptics: Option<HapticInbox>,
    /// Optional session-scoped OS text shaping & glyph rasterization callbacks
    /// backed by `ExactWorldSurface` (`TextRunShaper` + `Canvas.drawGlyphs`).
    pub os_text: Option<OsTextCallbacks>,
}

impl Boot {
    pub fn assets(&self) -> &AssetManager {
        &self.assets
    }
}

pub trait Product {
    /// Run on the shell's frame thread after thermal setup admits startup.
    fn run(boot: Boot, frame: &mut FrameHandle<NativeWindow>) -> std::result::Result<(), String>;

    /// Return whether the product's key map handles this Android key code.
    fn claims_key(code: i32) -> bool;
}

struct Activity {
    surface: Surface<NativeWindow>,
    clock: LaunchClock,
    thermal: Option<Thermal>,
    posts: PostInbox,
    haptics: HapticInbox,
}

// Only this Activity's private, main-thread callbacks hold the issued handle.
macro_rules! entry {
    ($name:ident $(<$product:ident>)? ($env:ident $(, $arg:ident: $ty:ty)*) -> $out:ty $body:block) => {
        #[allow(non_snake_case)]
        unsafe extern "system" fn $name<'local $(, $product: Product)?>(
            mut env: EnvUnowned<'local>, _: JClass<'local>, $($arg: $ty),*
        ) -> $out {
            env.with_env(|$env| -> Result<_> { $body }).resolve::<ThrowRuntimeExAndDefault>()
        }
    };
    ($name:ident $(<$product:ident>)? ($env:ident, $activity:ident $(, $arg:ident: $ty:ty)*) -> $out:ty $body:block) => {
        entry!($name $(<$product>)? ($env, handle: jlong $(, $arg: $ty)*) -> $out {
            let $activity = unsafe { &mut *(handle as *mut Activity) };
            $body
        });
    };
}

mod world_surface;

macro_rules! jni_extent {
    ($name:ident, $handler:ident, ($($parameters:tt)*), ($($arguments:tt)*)) => {
        entry!($name(env, activity, $($parameters)*) -> () {
            if activity.thermal.is_some() {
                crate::view_reports::$handler(env, &mut activity.surface, $($arguments)*, activity.clock.stamps().0)?;
            }
            Ok(())
        });
    };
}

macro_rules! jni_insets {
    ($name:ident, $handler:ident, ($($parameters:tt)*), ($($arguments:tt)*)) => {
        entry!($name(env, activity, $($parameters)*) -> () {
            crate::view_reports::$handler(
                env, &mut activity.surface, $($arguments)*, activity.clock.stamps().0,
            )
        });
    };
}

macro_rules! adapt {
    ($name:ident, fingerprint($handler:ident)) => {
        entry!($name(_env) -> jlong { Ok($handler() as jlong) });
    };
    ($name:ident, mount($handler:ident)) => {
        entry!($name<P>(env, activity: JObject<'local>, game: JString<'local>, assets: JObject<'local>, files: JString<'local>) -> jlong {
            let report = report_to(env, activity)?;
            let clock = LaunchClock::for_activity();
            let (main, frame) = ShellCrossing::new().split();
            let game = (!game.is_null()).then(|| game.try_to_string(env)).transpose()?;
            let files_dir = files.try_to_string(env)?.into();
            let asset_ref = env.new_global_ref(&assets)?;
            let raw = unsafe { AAssetManager_fromJava(env.get_raw().cast(), assets.as_raw().cast()) };
            let mounted = Thermal::$handler(main, clock, report, |report| {
                let ptr = NonNull::new(raw).ok_or("Supply the Activity's AssetManager.")?;
                let boot = Boot {
                    game,
                    files_dir,
                    assets: unsafe { AssetManager::from_ptr(ptr) },
                    _java: asset_ref,
                    clock,
                    report: report.clone(),
                    posts: PostInbox::new(),
                    record: None,
                    haptics: None,
                    os_text: None,
                };
                let (start, _) = start_frame(frame, move |frame| P::run(boot, frame), report)?;
                Ok(start)
            });
            Ok(mounted.map_or(0, |(surface, thermal)| {
                Box::into_raw(Box::new(Activity {
                    surface,
                    clock,
                    thermal: Some(thermal),
                    posts: PostInbox::new(),
                    haptics: HapticInbox::new(),
                })) as jlong
            }))
        });
    };
    ($name:ident, surface($handler:ident)) => {
        entry!($name(env, activity, holder: jlong, surface: JObject<'local>) -> () {
            if activity.thermal.is_some() {
                let stamps = activity.clock.stamps();
                let window = unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) };
                activity.surface.$handler(holder, window, stamps);
            }
            Ok(())
        });
    };
    ($name:ident, extent($handler:ident)) => {
        extent_entry!(jni_extent, $name, $handler);
    };
    ($name:ident, holder($handler:ident)) => {
        entry!($name(_env, handle: jlong, holder: jlong) -> jlong {
            let mut activity = unsafe { Box::from_raw(handle as *mut Activity) };
            activity.surface.$handler(holder, activity.clock.stamps().0);
            Ok(if activity.surface.retains_handle(activity.thermal.is_some()) { Box::into_raw(activity) as jlong } else { 0 })
        });
    };
    ($name:ident, insets($handler:ident)) => {
        insets_entry!(jni_insets, $name, $handler);
    };
    ($name:ident, stamp($handler:ident, $edge:expr $(, $arg:ident: $ty:ty)?)) => {
        entry!($name(_env, activity $(, $arg: $ty)?) -> () {
            let (wall, input) = activity.clock.stamps();
            activity.surface.main.$handler($edge, wall, input);
            Ok(())
        });
    };
    ($name:ident, close($handler:ident, $edge:expr)) => {
        entry!($name(_env, handle: jlong) -> jlong {
            let mut activity = unsafe { Box::from_raw(handle as *mut Activity) };
            let (wall, input) = activity.clock.stamps();
            activity.posts.close();
            activity.surface.main.$handler($edge, wall, input);
            drop(activity.thermal.take());
            // The holder may call back after onDestroy returns.
            Ok(if activity.surface.retains_handle(false) { Box::into_raw(activity) as jlong } else { 0 })
        });
    };
    ($name:ident, event($handler:ident, key)) => {
        entry!($name<P>(env, activity, event: JObject<'local>) -> jboolean {
            events::key(env, &event, P::claims_key, |input| activity.surface.main.$handler(input))
        });
    };
    ($name:ident, event($handler:ident, $decode:ident)) => {
        entry!($name(env, activity, event: JObject<'local>) -> jboolean {
            events::$decode(env, &event, |motion| activity.surface.main.$handler(motion))
        });
    };
}

macro_rules! implementation {
    ($name:ident, mount($handler:ident), $product:ident) => {
        $name::<$product>
    };
    ($name:ident, event($handler:ident, key), $product:ident) => {
        $name::<$product>
    };
    ($name:ident, $adapter:ident($($data:tt)*), $product:ident) => {
        $name
    };
}

/// # Safety
/// Call this from the product's JNI_OnLoad on the thread loading the Activity.
pub unsafe fn register<P: Product>(raw: *mut RawJavaVm) -> jint {
    let vm = unsafe { JavaVM::from_raw(raw) };
    macro_rules! methods {
        ($($name:ident, $sig:literal, $params:literal, $units:literal, $adapter:ident($($data:tt)*);)*) => {{
            $(adapt!($name, $adapter($($data)*));)*
            [$(NativeMethod::from_raw_parts(
                JNIStr::from_cstr(CStr::from_bytes_with_nul(concat!(stringify!($name), "\0").as_bytes()).unwrap()).unwrap(),
                jni_str!($sig),
                implementation!($name, $adapter($($data)*), P) as *mut c_void,
            )),*]
        }};
    }
    let shared = boundary!(methods);
    let activity_ok = vm
        .attach_current_thread_for_scope(|env| -> Result<()> {
            match env.find_class(jni_str!("dev/exact/shell/ExactSurfaceActivity")) {
                Ok(class) => unsafe { env.register_native_methods(&class, &shared) },
                Err(err) => {
                    env.exception_clear();
                    Err(err)
                }
            }
        })
        .is_ok();
    let world_ok = unsafe { world_surface::register_world_surface::<P>(&vm, &shared) };
    if activity_ok || world_ok {
        ::jni::sys::JNI_VERSION_1_6
    } else {
        ::jni::sys::JNI_ERR
    }
}
