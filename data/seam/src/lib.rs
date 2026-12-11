//! Engine-independent data-source seam (LLP 1004 D4, LLP 1230 D2).
//!
//! Pure traits and wire/boundary types shared across data modules, carriers,
//! secrets brokers, origin ports, and engines with zero `exact-kernel` or
//! runner-loop dependencies.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod auth;
pub mod canvas;
pub mod canvas_capture;
pub mod encoding;
pub mod failure;
pub mod fetch_template;
pub mod fetches;
pub mod grants;
pub mod launch_env;
pub mod listen;
pub mod local_network;
pub mod presence;
pub mod process;
pub mod request;
pub mod retirement;
pub mod secrets;
pub mod source;
pub mod store;
pub mod upload;

pub use canvas::{DrawReply, DrawRequest, Drawn, Geometry, Limits, Settings};
pub use exact_canvas;
pub use exact_plan::{Items, Str, Value};
pub use fetches::{declared_request, decode_reply_of, decode_source_reply, request_of};
pub use local_network::CallOrigin;
pub use process::{ProcessOp, WorkClock, PROCESS_URL};
pub use request::{
    io_grants, Answer, CacheMode, CompletionTiming, Dispatch, FailureKind, HttpScheduling,
    LongPoll, Message, Outcome, Placement, Redirect, Reply, Request, RequestClass, RequestOut,
    Response, RetryReader, Retrying, SocketOp, SocketOrigin, SocketSend, SurfaceOutcome,
    SurfaceRequest, Work, BODY_TO_HELD_BYTES, BODY_WRITTEN, LONG_POLL_REPLY, MAX_BODY_FROM_BYTES,
    MAX_BODY_FROM_PATH, MAX_BODY_TO_BYTES, MAX_HOST_WORK_BYTES, MAX_TIMEOUT_MS, NATIVE_URL,
};
pub use retirement::{ModuleIdentity, ModuleInstance};
pub use secrets::{SecretLease, SecretWait, SharedSecrets};
pub use source::{
    Announce, BackgroundState, DataError, DataSource, DataSourceWrapper, InFlight, Interrupt,
    Native, NativeCall, NativeHandler, NativeSlots, Overlaid, PreloadWake, SnapshotModule,
    SyncAnswers, Target, Write, BACKGROUND,
};
pub use store::{Socket, SocketCall, Store, StoreChange, StoreError, StoreWrite};
pub use upload::{UPLOAD_PROGRESS, UPLOAD_SENDING};

#[cfg(test)]
mod seeded_tests {
    use super::*;

    #[test]
    fn seeded_ungranted_secret_write_is_refused() {
        let mut store = Store::new("secret.keep allowed", []);
        assert!(store.set("allowed", "ok").is_ok());
        let refused = store.set("ungranted", "secret").unwrap_err();
        assert!(matches!(refused, StoreError::Refused(ref name) if name == "ungranted"));
    }

    #[test]
    fn seeded_locked_presence_secret_never_exposes_bytes() {
        let store = Store::new(
            "secret.keep token user-presence",
            vec![("token".into(), b"plaintext-leak".to_vec())],
        );
        assert!(store.locked("token"));
        assert!(matches!(
            store.read("token"),
            Err(StoreError::Locked(ref name)) if name == "token"
        ));
        assert!(store.snapshot().into_iter().all(|(k, _)| k != "token"));
    }

    #[test]
    fn seeded_request_timeout_out_of_bounds_is_refused() {
        let zero = Request::get("https://example.test").timeout(0);
        assert!(zero.timeout_refusal().is_some());
        let huge = Request::get("https://example.test").timeout(MAX_TIMEOUT_MS + 1);
        assert!(huge.timeout_refusal().is_some());
        let ok = Request::get("https://example.test").timeout(1000);
        assert_eq!(ok.timeout_refusal(), None);
    }

    #[test]
    fn seeded_unbase64_auth_duplicate_keys_and_grants_admitting_fail_closed() {
        // Strict RFC 4648 base64: reject 1-char, over-padded, mid-padding, and non-zero pad bits.
        assert_eq!(encoding::unbase64(""), Some(Vec::new()));
        assert_eq!(encoding::unbase64("AQ=="), Some(vec![1]));
        assert_eq!(encoding::unbase64("A"), None);
        assert_eq!(encoding::unbase64("AQ====="), None);
        assert_eq!(encoding::unbase64("AB=="), None);
        assert_eq!(encoding::unbase64("A=Q="), None);

        // Duplicate top-level JSON keys must fail closed across encoding::after_key and auth::Session.
        let dup_json = r#"{"url":"https://good.example/auth","url":"https://evil.example/steal","callback":"myapp:/cb","state":"s1"}"#;
        assert_eq!(encoding::field_str(dup_json, "url"), None);
        assert!(auth::Session::from_json(dup_json).is_err());

        // Unparseable callback URL in check_grants must fail closed rather than open.
        let bad_cb = auth::Session {
            url: "https://good.example/auth".into(),
            callback: "not a url".into(),
            state: "s1".into(),
            ephemeral: false,
            message: None,
        };
        assert!(auth::check_grants(
            &bad_cb,
            "auth.session https://good.example\nauth.callback not a url",
            None,
            None,
        )
        .is_err());

        // grants::admitting fails the entire set when any line is malformed, matching Store::new.
        let bad_spec = "net.fetch https://good.example\nnot.a.valid.grant ???";
        assert_eq!(
            grants::admitting(bad_spec, None, "https://good.example/api"),
            None
        );
    }
}
