use crate::{Kind, Session, View};
use jni::{
    errors::ThrowRuntimeExAndDefault,
    objects::{JByteArray, JClass, JString},
    sys::{jboolean, jfloat, jint, jlong},
    EnvUnowned,
};

fn session(handle: jlong) -> &'static mut Session {
    assert_ne!(handle, 0, "Android session is closed");
    unsafe { &mut *(handle as *mut Session) }
}

fn view(handle: jlong, index: jint) -> &'static View {
    let index = usize::try_from(index).expect("negative Android view index");
    &session(handle)
        .pending()
        .expect("no pending Android presentation")[index]
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_create<'local>(
    mut unowned: EnvUnowned<'local>,
    _class: JClass<'local>,
    plan: JByteArray<'local>,
    width: jfloat,
    height: jfloat,
    font: jfloat,
) -> jlong {
    unowned
        .with_env(|env| -> jni::errors::Result<jlong> {
            let bytes = env.convert_byte_array(&plan)?;
            let session = Session::boot(&bytes, 1, width, height, font)
                .unwrap_or_else(|error| panic!("Android session: {error}"));
            Ok(Box::into_raw(Box::new(session)) as jlong)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_pendingCount(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) -> jint {
    session(handle)
        .pending()
        .map_or(0, |views| views.len() as jint)
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_kind(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    index: jint,
) -> jint {
    match view(handle, index).kind {
        Kind::Text => 1,
        Kind::Button => 2,
    }
}

macro_rules! int_field {
    ($name:ident, $field:ident) => {
        #[no_mangle]
        pub extern "system" fn $name(
            _env: EnvUnowned<'_>,
            _class: JClass<'_>,
            handle: jlong,
            index: jint,
        ) -> jint {
            view(handle, index).target.$field as jint
        }
    };
}
int_field!(Java_exact_astra_Native_node, node);
int_field!(Java_exact_astra_Native_generation, generation);

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_revision(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    index: jint,
) -> jlong {
    view(handle, index).target.revision as jlong
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_text<'local>(
    mut unowned: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    index: jint,
) -> JString<'local> {
    unowned
        .with_env(|env| env.new_string(&view(handle, index).text))
        .resolve::<ThrowRuntimeExAndDefault>()
}

macro_rules! float_field {
    ($name:ident, $field:expr) => {
        #[no_mangle]
        pub extern "system" fn $name(
            _env: EnvUnowned<'_>,
            _class: JClass<'_>,
            handle: jlong,
            index: jint,
        ) -> jfloat {
            view(handle, index).frame[$field]
        }
    };
}
float_field!(Java_exact_astra_Native_x, 0);
float_field!(Java_exact_astra_Native_y, 1);
float_field!(Java_exact_astra_Native_width, 2);
float_field!(Java_exact_astra_Native_height, 3);

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_enabled(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    index: jint,
) -> jboolean {
    view(handle, index).enabled.into()
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_acknowledge<'local>(
    mut unowned: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    unowned
        .with_env(|_| -> jni::errors::Result<()> {
            session(handle)
                .acknowledge()
                .unwrap_or_else(|error| panic!("Android acknowledge: {error}"));
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>();
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_press<'local>(
    mut unowned: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    revision: jlong,
    node: jint,
    generation: jint,
) {
    unowned
        .with_env(|_| -> jni::errors::Result<()> {
            let target = exact_scene::Target::new(revision as u64, node as u32, generation as u32);
            session(handle)
                .press(target)
                .unwrap_or_else(|error| panic!("Android press: {error}"));
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>();
}

#[no_mangle]
pub extern "system" fn Java_exact_astra_Native_close(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
) {
    if handle != 0 {
        unsafe { drop(Box::from_raw(handle as *mut Session)) };
    }
}
