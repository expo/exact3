//! Request classification invariants (`Request::is_plain_http`, `HttpScheduling`,
//! `PROCESS_URL`, `AUTH_URL`, and `RequestClass`) migrated from `runner/tests/request_class.rs`
//! (LLP 1230 D8).
use exact_data_seam::{auth::AUTH_URL, HttpScheduling, Request, PROCESS_URL};

#[test]
fn plain_http_requests_classify_every_method_and_exclude_non_plain_work() {
    for method in [
        "GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "TRACE",
    ] {
        let request = Request {
            method: method.into(),
            ..Request::get("https://example.test/data")
        };
        assert!(request.is_plain_http(), "{method}");
    }

    let get = || Request::get("https://example.test/data");
    for request in [
        get().body_to("app:/cache/reply"),
        Request::post_json("https://example.test/data", "").body_from("app:/data/body"),
        Request {
            stream: true,
            ..get()
        },
        Request::storage(b"{}".to_vec()),
        Request::continuation(1),
        Request::capture_surface("canvas"),
        Request {
            socket: true,
            ..get()
        },
        Request {
            listen: Some(Box::default()),
            ..get()
        },
        get().long_poll("cursor", "id"),
        get().upload_progress(),
        Request::native(vec![]),
        get().independent_http(4096),
    ] {
        assert!(!request.is_plain_http(), "{request:?}");
    }

    for url in [PROCESS_URL, AUTH_URL] {
        let request = Request {
            url: url.into(),
            ..get()
        };
        assert_eq!(request.http, HttpScheduling::Ordered);
        assert!(!request.is_plain_http(), "{url}");
    }
}
