use super::*;
use crate::{session_create, Loan};
use exact_engine_interim::Links;
use exact_engine_worker::Notification;
use exact_scene::Header;
use jni::{InitArgsBuilder, JavaVM};
use std::sync::mpsc::channel;
use std::time::Duration;

crate::android_jni!(Links::CORE);
use exact_android_exports::*;

fn static_text_plan() -> Vec<u8> {
    contract::compile(include_str!("../../tests/fixtures/static-text.contract"))
        .unwrap()
        .encode()
}

#[test]
fn shell_checks_kind_and_keeps_a_closed_address() {
    let app = Box::into_raw(Shell::new(Kind::App, 1_u32));
    let session = Box::into_raw(Shell::new(Kind::Session, 2_u32));
    assert!(unsafe { Shell::<u32>::at(app as i64, Kind::Session) }.is_err());
    assert!(unsafe { Shell::<u32>::at(session as i64, Kind::App) }.is_err());
    let shell = unsafe { Shell::<u32>::at(session as i64, Kind::Session) }.unwrap();
    assert_eq!(*shell.open().unwrap(), 2);
    shell.close().unwrap();
    assert!(shell.open().is_err());
    assert!(shell.close().is_err());
    unsafe {
        drop(Box::from_raw(session));
        drop(Box::from_raw(app));
    }
}

#[test]
fn packed_control_record_carries_optional_ticket_and_ordered_notices() {
    let ticket = u128::from_le_bytes(*b"0123456789abcdef");
    let empty = Drain {
        revision: Ok(None),
        notifications: vec![],
    };
    assert_eq!(empty.control_record(), [0; 17]);
    let lent = Drain {
        revision: Ok(Some(Loan {
            ticket,
            header: Header::default(),
        })),
        notifications: vec![],
    };
    assert_eq!(
        lent.control_record(),
        [b"\x01".as_slice(), b"0123456789abcdef", &[0; 16]].concat()
    );

    let drain = Drain {
        revision: Err("retry".into()),
        notifications: vec![
            Notification::Opened {
                sequence: 4,
                result: Ok("/".into()),
            },
            Notification::Verdict {
                sequence: 5,
                verdict: exact_engine_api::Verdict::Delayed,
            },
            Notification::Stopped {
                unrun: vec![6, 7],
                panicked: true,
            },
        ],
    };
    let mut expected =
        b"\x00\x05\x00\x00\x00\x00\x00\x00\x00\x03\x00\x00\x00\x00\x00\x00\x00retry".to_vec();
    expected.extend([1]);
    expected.extend(4_u64.to_le_bytes());
    expected.extend([1]);
    expected.extend(1_u64.to_le_bytes());
    expected.extend(b"/");
    expected.extend([0]);
    expected.extend(5_u64.to_le_bytes());
    expected.extend([3]);
    let fix = exact_engine_api::Verdict::Delayed.fix();
    expected.extend((fix.len() as u64).to_le_bytes());
    expected.extend(fix.as_bytes());
    expected.extend([2, 1]);
    expected.extend(2_u64.to_le_bytes());
    expected.extend(6_u64.to_le_bytes());
    expected.extend(7_u64.to_le_bytes());
    assert_eq!(drain.control_record(), expected);
}

#[test]
#[ignore = "requires a local JVM"]
fn jvm_reads_the_lent_header_and_rejects_late_or_wrong_handles() {
    let vm = JavaVM::new(InitArgsBuilder::new().build().unwrap()).unwrap();
    vm.attach_current_thread(|env| -> Result<()> {
        let bytes = env.byte_array_from_slice(&static_text_plan())?;
        let file = env.new_string("files")?;
        let cache = env.new_string("cache")?;
        let app_raw = unsafe {
            Java_dev_exact_core_ExactJni_appCreate(
                EnvUnowned::from_raw(env.get_raw()),
                JClass::null(),
                bytes,
                file,
                cache,
            )
        };
        assert_ne!(app_raw, 0);
        let (wake, wakes) = channel();
        let mut application = unsafe { app(app_raw) }.unwrap().open().unwrap();
        let id = 0x0102_0304;
        let native_session = session_create(
            &application.app,
            Links::CORE,
            id,
            390.,
            720.,
            1.,
            1.,
            [0; 24],
            move || {
                let _ = wake.send(());
            },
        )
        .unwrap();
        let session_raw = application.own(native_session);
        drop(application);
        wakes.recv_timeout(Duration::from_secs(2)).unwrap();

        let drain = |env: &mut Env<'_>, raw| unsafe {
            Java_dev_exact_core_ExactJni_sessionDrain(
                EnvUnowned::from_raw(env.get_raw()),
                JClass::null(),
                raw,
            )
        };
        let control = drain(env, session_raw);
        assert!(!control.is_null());
        let control = unsafe { JObject::from_raw(env, control) };
        let get_long = |env: &mut Env<'_>, view: &JObject<'_>, offset| {
            env.call_method(
                view,
                jni_str!("getLong"),
                jni_sig!("(I)J"),
                &[JValue::Int(offset)],
            )
            .and_then(|v| v.j())
        };
        let low = get_long(env, &control, 1)?;
        let high = get_long(env, &control, 9)?;
        let header = unsafe {
            Java_dev_exact_core_ExactJni_sessionRevisionRange(
                EnvUnowned::from_raw(env.get_raw()),
                JClass::null(),
                session_raw,
                low,
                high,
                -1,
            )
        };
        assert!(!header.is_null());
        let header = unsafe { JObject::from_raw(env, header) };
        let header = JByteBuffer::cast_local(env, header)?;
        assert_eq!(env.get_direct_buffer_capacity(&header)?, 44);
        assert!(env
            .call_method(&header, jni_str!("isReadOnly"), jni_sig!("()Z"), &[])?
            .z()?);
        assert_eq!(get_long(env, &header, 0)? as u64, id);
        assert_eq!(get_long(env, &header, 8)?, 1);
        env.delete_local_ref(header);

        let destroy_app = |env: &mut Env<'_>, raw| unsafe {
            Java_dev_exact_core_ExactJni_appDestroy(
                EnvUnowned::from_raw(env.get_raw()),
                JClass::null(),
                raw,
            )
        };
        let destroy_session = |env: &mut Env<'_>, raw| unsafe {
            Java_dev_exact_core_ExactJni_sessionDestroy(
                EnvUnowned::from_raw(env.get_raw()),
                JClass::null(),
                raw,
            )
        };

        assert!(drain(env, app_raw).is_null());
        assert!(env.exception_check());
        env.exception_clear();
        destroy_app(env, session_raw);
        assert!(env.exception_check());
        env.exception_clear();
        destroy_session(env, session_raw);
        assert!(!env.exception_check());
        destroy_session(env, session_raw);
        assert!(env.exception_check());
        env.exception_clear();
        assert!(drain(env, session_raw).is_null());
        assert!(env.exception_check());
        env.exception_clear();
        destroy_app(env, app_raw);
        assert!(!env.exception_check());
        destroy_app(env, app_raw);
        assert!(env.exception_check());
        env.exception_clear();
        Ok(())
    })
    .unwrap();
}

#[cfg(feature = "ibex-carrier")]
#[test]
fn ibex_carrier_shell_enforces_kind_and_close_isolation() {
    // Compile-time proof that all three JNI symbols expand under `--features ibex-carrier`.
    let _ = (
        Java_dev_exact_core_ExactJni_ibexCarrierCreate as *const () as usize,
        Java_dev_exact_core_ExactJni_ibexCarrierCall as *const () as usize,
        Java_dev_exact_core_ExactJni_ibexCarrierDestroy as *const () as usize,
    );
    let carrier = Box::into_raw(Shell::new(Kind::IbexCarrier, 7_u32));
    assert!(unsafe { Shell::<u32>::at(carrier as i64, Kind::App) }.is_err());
    assert!(unsafe { Shell::<u32>::at(carrier as i64, Kind::Session) }.is_err());
    let shell = unsafe { Shell::<u32>::at(carrier as i64, Kind::IbexCarrier) }.unwrap();
    assert_eq!(*shell.open().unwrap(), 7);
    shell.close().unwrap();
    assert!(shell.open().is_err());
    assert!(shell.close().is_err());
    unsafe { drop(Box::from_raw(carrier)) };
}

#[cfg(feature = "gestures")]
#[test]
fn gesture_session_shell_enforces_kind_and_close_isolation() {
    // Compile-time proof that all nine JNI symbols expand under `--features gestures`.
    let _ = (
        Java_dev_exact_core_ExactJni_gestureSessionCreate as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureSessionDestroy as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureRegisterDsl as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureScrollArbitration as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureStepPointer as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureAdvance as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureNextDeadline as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureDetachNode as *const () as usize,
        Java_dev_exact_core_ExactJni_gestureTakeHaptics as *const () as usize,
    );
    let session = Box::into_raw(Shell::new(
        Kind::GestureSession,
        AndroidGestureSession::new(8.0),
    ));
    assert!(unsafe { Shell::<AndroidGestureSession>::at(session as i64, Kind::App) }.is_err());
    assert!(unsafe { Shell::<AndroidGestureSession>::at(session as i64, Kind::Session) }.is_err());
    let shell = unsafe { Shell::<AndroidGestureSession>::at(session as i64, Kind::GestureSession) }
        .unwrap();
    assert_eq!(shell.open().unwrap().scaled_touch_slop(), 8.0);
    shell.close().unwrap();
    assert!(shell.open().is_err());
    assert!(shell.close().is_err());
    unsafe { drop(Box::from_raw(session)) };
}
