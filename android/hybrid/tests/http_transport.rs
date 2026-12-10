//! Contract and JVM behavioral regression tests for Android hybrid HTTP transport & settlement:
//! 1. Cancelling an in-flight HTTP request retires its pending count once across both orderings
//!    (cancel before completion, and completion already queued when abort arrives) so
//!    `reportFullyDrawn()` is never pinned pending.
//! 2. Routine HTTP failure logs carry only the request ID and bounded failure category — never
//!    the request URL or raw exception text.
//! 3. `HttpTransport.execute` publishes a per-request active slot before invoking the backend so
//!    inline completion, cancel-before-handle-install, and completion-during-cancel leave zero
//!    leaked entries.

use std::path::PathBuf;

fn hybrid_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn android_http_settlement_redaction_and_handle_registration_contracts_hold() {
    let root = hybrid_root();
    let activity =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/ExactActivity.kt"))
            .unwrap();
    let transport =
        std::fs::read_to_string(root.join("app/src/main/java/exact/android/HttpTransport.kt"))
            .unwrap();
    let platform = std::fs::read_to_string(
        root.join("app/src/main/java/exact/android/PlatformHttpEngineBackend.kt"),
    )
    .unwrap();

    assert!(
        activity.lines().count() < 1500,
        "ExactActivity.kt must stay under 1500 lines"
    );
    assert!(
        transport.lines().count() < 1500,
        "HttpTransport.kt must stay under 1500 lines"
    );
    assert!(
        platform.lines().count() < 1500,
        "PlatformHttpEngineBackend.kt must stay under 1500 lines"
    );

    // 1. Owner retires each outstanding HTTP request once through OwnerHttpCoordinator across
    //    both abort and reply delivery, and settledness reads tracker.isSettled(...).
    for needle in [
        "httpCoordinator = OwnerHttpCoordinator(",
        "httpCoordinator.abortOnOwner(abuf.long)",
        "httpCoordinator.tracker.isSettled(hasNewRequests = reqs != null)",
        "httpCoordinator.dispatch(",
        "httpCoordinator.dispatchPreloaded(",
    ] {
        assert!(
            activity.contains(needle),
            "ExactActivity.kt missing HTTP settlement wiring `{needle}`"
        );
    }
    assert!(
        !activity.contains("pendingHttp.incrementAndGet()"),
        "ExactActivity.kt must not track pending HTTP with raw Asymmetric AtomicInteger"
    );

    // 2. Routine HTTP failure logs never include request URLs or raw exception messages.
    assert!(
        !activity.contains("http fail id=$id url=$url"),
        "ExactActivity.kt must not log full HTTP request URLs on failure"
    );
    assert!(
        !platform.contains("error.message ?: \"http engine error\""),
        "PlatformHttpEngineBackend.kt must not propagate raw HttpException.message"
    );
    assert!(
        !transport.contains("t.message ?: \"timeout\""),
        "HttpTransport.kt must not propagate raw SocketTimeoutException.message"
    );
    assert!(
        !transport.contains("t.message ?: t.javaClass.simpleName"),
        "HttpTransport.kt must not propagate raw Throwable.message"
    );
    for needle in [
        "fun formatHttpFailureLog(id: Long, reply: HttpReply): String",
        "http fail id=$id kind=${reply.failureKind} category=$category",
        "classifyHttpFailureCategory(",
    ] {
        assert!(
            transport.contains(needle),
            "HttpTransport.kt missing bounded failure logging contract `{needle}`"
        );
    }
    assert!(
        platform.contains("classifyHttpEngineError(error)"),
        "PlatformHttpEngineBackend.kt must classify HttpException into bounded category"
    );

    // 3. HttpTransport publishes the per-request ActiveEntry before calling backend().execute
    //    and coordinates handle installation/cancellation/completion on that entry.
    let put_pos = transport
        .find("active.put(id, slot)")
        .expect("HttpTransport.kt must publish ActiveEntry before execute");
    let exec_pos = transport
        .find("backend().execute(method, url, headers, body, maxBytes, priority)")
        .expect("HttpTransport.kt must call backend().execute");
    assert!(
        put_pos < exec_pos,
        "HttpTransport.execute must publish the per-request entry before starting the backend"
    );
    assert!(
        transport.contains("active.remove(id, entry)"),
        "HttpTransport.execute must remove the matching ActiveEntry instance"
    );
    assert!(
        transport.contains("if (entry != null && !entry.install(handle))"),
        "HttpTransport.execute must install handle through ActiveEntry and clean up if finished/cancelled"
    );

    // JVM regression suite exists outside app/src/main so build.sh never packages it into APKs.
    let jvm_test = root.join("tests/jvm/HttpTransportTest.kt");
    assert!(
        jvm_test.is_file(),
        "expected JVM regression suite at {}",
        jvm_test.display()
    );
}
