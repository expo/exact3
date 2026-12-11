use super::*;
#[cfg(feature = "delivery")]
use crate::handles::SharedShell;
use crate::{session_create, Loan};
use exact_core_plan::Links;
use exact_engine_worker::Notification;
use exact_scene::Header;
use jni::{InitArgsBuilder, JavaVM};
use std::sync::mpsc::channel;
use std::time::Duration;

const CORE_LINKS: Links = Links {
    routes: None,
    data: None,
    fetches: None,
    ..exact_core_link::DYNAMIC
};

crate::android_jni!(CORE_LINKS);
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
            CORE_LINKS,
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

#[cfg(feature = "delivery")]
#[test]
fn delivery_shell_enforces_kind_and_close_isolation() {
    let _ = (
        Java_dev_exact_core_ExactDelivery_nativeOpen as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeOpenBootstrap as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeStatus as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeOpenAsset as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeOpenApp as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeMarkFirstPixel as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeMarkHealthy as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeMarkAbnormalExit as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeMarkCleanExit as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeMarkCrashMarker as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeReportUnhealthy as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeSuspend as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeResume as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeAbandon as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeStageMetadata as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeStageBlobFile as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeActivate as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeApplyUpdate as *const () as usize,
        Java_dev_exact_core_ExactDelivery_nativeDestroy as *const () as usize,
    );
    let java: std::collections::BTreeSet<_> =
        include_str!("../../java/dev/exact/core/ExactDelivery.java")
            .split("static native ")
            .skip(1)
            .map(|rest| {
                rest.split('(')
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .last()
                    .unwrap()
            })
            .collect();
    let exported: std::collections::BTreeSet<_> = include_str!("delivery_entries.rs")
        .split("Java_dev_exact_core_ExactDelivery_")
        .skip(1)
        .map(|rest| rest.split('(').next().unwrap())
        .collect();
    assert_eq!(java.len(), 19);
    assert_eq!(java, exported, "every Java native has its JNI export");
    let delivery_java = include_str!("../../java/dev/exact/core/ExactDelivery.java");
    assert!(
        delivery_java.contains("private final AtomicLong handle;")
            && delivery_java.contains("handle.getAndSet(0L)"),
        "ExactDelivery.close() must atomically claim handle via AtomicLong.getAndSet(0L)"
    );
    assert!(
        delivery_java.contains("try (OutputStream out = sink)"),
        "ExactDelivery.stageBlobStream must use try-with-resources so close IOExceptions are suppressed"
    );
    assert!(parse_nonneg_u64(-1, "nowMs").is_err());
    assert_eq!(parse_nonneg_u64(0, "nowMs").unwrap(), 0);
    assert!(parse_positive_u64(0, "nowSecs").is_err());
    assert!(parse_positive_u64(-5, "nowSecs").is_err());
    assert_eq!(parse_positive_u64(10, "nowSecs").unwrap(), 10);
    let raw = Box::into_raw(SharedShell::new(Kind::Delivery, 9_u32));
    let app_raw = Box::into_raw(Shell::new(Kind::App, 1_u32));
    assert!(unsafe { Shell::<u32>::at(raw as i64, Kind::App) }.is_err());
    assert!(unsafe { Shell::<u32>::at(raw as i64, Kind::Session) }.is_err());
    assert!(unsafe { SharedShell::<u32>::at(app_raw as i64, Kind::Delivery) }.is_err());
    let address = raw as i64;
    let opened = std::thread::spawn(move || {
        let shell = unsafe { SharedShell::<u32>::at(address, Kind::Delivery) }.unwrap();
        *shell.open().unwrap()
    });
    assert_eq!(opened.join().unwrap(), 9, "another thread opens the handle");
    let shell = unsafe { SharedShell::<u32>::at(raw as i64, Kind::Delivery) }.unwrap();
    assert_eq!(shell.try_with(|value| *value), Some(9));
    let closer = std::thread::spawn(move || {
        unsafe { SharedShell::<u32>::at(address, Kind::Delivery) }
            .unwrap()
            .close()
    });
    closer.join().unwrap().unwrap();
    assert!(shell.open().is_err());
    assert_eq!(shell.try_with(|value| *value), None);
    assert!(shell.close().is_err());
    unsafe {
        drop(Box::from_raw(raw));
        drop(Box::from_raw(app_raw));
    }
}

#[cfg(feature = "delivery")]
#[test]
fn delivery_handle_serves_background_threads_and_reports_closed_after_destroy() {
    use crate::delivery::{BootstrapTrust, HostConfig};
    use exact_delivery::{BinaryEnvelope, Blob, Schema};
    use sha2::Digest;

    let tmp = tempfile::tempdir().unwrap();
    let plan = static_text_plan();
    let app = app_create(&plan, tmp.path().join("files"), tmp.path().join("cache")).unwrap();
    let embedded = tmp.path().join("embedded");
    std::fs::create_dir_all(&embedded).unwrap();
    std::fs::write(embedded.join("app.plan"), &plan).unwrap();
    let schema = Schema {
        min_read: 1,
        max_read: 1,
        writes: 1,
    };
    let config = HostConfig {
        store_root: "delivery-store".into(),
        embedded_dir: embedded,
        envelope: BinaryEnvelope {
            target: "android-arm64".into(),
            runtime_abi: 1,
            plan_format: 1,
            grants: Default::default(),
            linked_capabilities: Default::default(),
            min_schema_version: 1,
            embedded_bundle_id: "android-v1".into(),
            plan_format_contract: None,
        },
        embedded_schema: schema,
        embedded_assets: [(
            "app.plan".to_string(),
            Blob {
                sha256: sha2::Sha256::digest(&plan).into(),
                bytes: plan.len() as u64,
            },
        )]
        .into(),
        bootstrap: BootstrapTrust {
            domain: "app.exact.android".into(),
            channel: "prod".into(),
            root_version: 1,
            root_text: "exact-trust-v1:root".into(),
            targets_seq_floor: 0,
            time_floor: 0,
        },
        schema_version: 1,
    };
    let host = app
        .open_delivery(&serde_json::to_vec(&config).unwrap())
        .unwrap();
    let raw = delivery_shell(host);
    let creator = std::thread::current().id();

    let background = std::thread::spawn(move || {
        let shell = unsafe { delivery(raw) }.expect("a background thread uses the handle");
        let host = shell.open().unwrap();
        assert!(host.status_json().contains("\"embedded\""));
        assert_eq!(host.open_asset("app.plan").unwrap(), static_text_plan());
        let worker = host.worker_thread_id().unwrap();
        let staged = host.stage_metadata_json(b"{}", 10).unwrap_err();
        let activated = host.activate(1, &"00".repeat(32)).unwrap_err();
        for refusal in [&staged, &activated] {
            assert!(!refusal.contains("thread"), "{refusal}");
        }
        (std::thread::current().id(), worker)
    });
    let (caller, worker) = background.join().unwrap();
    assert!(caller != creator && worker != creator && worker != caller);

    let marker =
        std::thread::spawn(move || delivery_mark_crash(unsafe { delivery(raw) }.unwrap(), 5));
    assert!(
        !marker.join().unwrap(),
        "an embedded launch arms no marker, and the call returns on any thread"
    );

    let closer = std::thread::spawn(move || unsafe { delivery(raw) }.unwrap().close());
    closer.join().unwrap().unwrap();
    let shell = unsafe { delivery(raw) }.unwrap();
    assert!(shell.open().err().unwrap().contains("closed"));
    assert!(!delivery_mark_crash(shell, 5));
    assert!(shell.close().is_err());
    unsafe { drop(Box::from_raw(raw as *mut SharedShell<AndroidDeliveryHost>)) };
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
        Java_dev_exact_core_ExactJni_gestureTakeCommits as *const () as usize,
    );
    assert_eq!(gesture_commit_array_len(0).unwrap(), 0);
    assert_eq!(gesture_commit_array_len(200).unwrap(), 600);
    assert!(gesture_commit_array_len((jint::MAX as usize / 3) + 1).is_err());
    assert!(gesture_commit_array_len(usize::MAX).is_err());
    let src = include_str!("../jni.rs");
    let fn_start = src
        .find("Java_dev_exact_core_ExactJni_gestureTakeCommits")
        .unwrap();
    let fn_end = fn_start
        + src[fn_start..]
            .find("Java_dev_exact_core_ExactJni_gestureObserveStyle")
            .unwrap();
    let fn_body = &src[fn_start..fn_end];
    assert!(
        fn_body.contains("env.delete_local_ref(s0)")
            && fn_body.contains("env.delete_local_ref(s1)")
            && fn_body.contains("env.delete_local_ref(s2)"),
        "gestureTakeCommits must delete per-commit local string refs"
    );
    assert!(
        !fn_body.contains("as jint"),
        "gestureTakeCommits must validate commit array length without unchecked `as jint`"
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
