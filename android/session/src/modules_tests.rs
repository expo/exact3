use crate::modules::{ModuleCall, ModuleDispatcher};

fn sample_call<'a>(
    session_id: u64,
    request_id: u64,
    package_id: &'a str,
    slice_name: &'a str,
) -> ModuleCall<'a> {
    ModuleCall {
        session_id,
        generation: 1,
        owner: 7,
        request_id,
        slice: (package_id, slice_name),
        operation: "writeText",
        args_json: r#"{"text":"hi"}"#,
    }
}

#[test]
fn two_sessions_are_isolated_with_zero_process_wide_state() {
    let mut a = ModuleDispatcher::new(10, [("@exact/clipboard".into(), "core".into())]);
    let mut b = ModuleDispatcher::new(20, [("@exact/haptics".into(), "waveforms".into())]);

    a.prepare_call(&sample_call(10, 1, "@exact/clipboard", "core"))
        .unwrap();
    assert!(b
        .prepare_call(&sample_call(20, 1, "@exact/clipboard", "core"))
        .is_err());
    b.prepare_call(&sample_call(20, 1, "@exact/haptics", "waveforms"))
        .unwrap();

    assert!(a.deliver_from_jni(1, true, "null".into(), "".into()));
    assert_eq!(a.drain_completions().len(), 1);
    assert_eq!(b.in_flight.len(), 1);
    assert!(b.drain_completions().is_empty());
}

#[test]
fn seeded_unlinked_module_dispatch_is_refused() {
    let mut empty = ModuleDispatcher::new(1, []);
    let err = empty
        .prepare_call(&sample_call(1, 1, "@exact/photos", "picker"))
        .unwrap_err();
    assert!(err.contains("unlinked Android module slice"), "{err}");
}

#[test]
fn seeded_stale_completion_after_cancel_or_destroy_is_dropped() {
    let mut dispatcher = ModuleDispatcher::new(5, [("@exact/photos".into(), "picker".into())]);
    dispatcher
        .prepare_call(&sample_call(5, 42, "@exact/photos", "picker"))
        .unwrap();
    assert!(dispatcher.cancel(42));
    assert!(!dispatcher.deliver_from_jni(42, true, "[]".into(), "".into()));
    assert!(dispatcher.drain_completions().is_empty());

    dispatcher
        .prepare_call(&sample_call(5, 43, "@exact/photos", "picker"))
        .unwrap();
    dispatcher.destroy();
    assert!(!dispatcher.deliver_from_jni(43, true, "[]".into(), "".into()));
    assert!(dispatcher
        .prepare_call(&sample_call(5, 44, "@exact/photos", "picker"))
        .is_err());
}

#[test]
fn generation_advance_retires_in_flight_calls_and_delivers_errors_cleanly() {
    let mut dispatcher = ModuleDispatcher::new(9, [("@exact/clipboard".into(), "core".into())]);
    dispatcher
        .prepare_call(&sample_call(9, 1, "@exact/clipboard", "core"))
        .unwrap();
    dispatcher.advance_generation();
    assert_eq!(dispatcher.generation, 2);
    assert!(!dispatcher.deliver_from_jni(1, true, "null".into(), "".into()));

    let mut call2 = sample_call(9, 2, "@exact/clipboard", "core");
    call2.generation = 2;
    dispatcher.prepare_call(&call2).unwrap();
    assert!(dispatcher.deliver_from_jni(2, false, "PERMISSION_DENIED".into(), "denied".into()));
    let done = dispatcher.drain_completions();
    assert_eq!(done.len(), 1);
    assert_eq!(
        done[0].2,
        Err(("PERMISSION_DENIED".into(), "denied".into()))
    );
}
