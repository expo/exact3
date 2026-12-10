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

#[test]
fn declared_fetch_request_handles_shared_dag_and_descending_record_fields() {
    use exact_data_seam::fetches::declared_request;
    use exact_plan::builder::PlanBuilder;
    use exact_plan::{TypeKind, Value};

    // 1. Reused nested record DAG (20 levels x 2 fields = 2^20 unshared nodes vs 21 plan rows).
    let mut b = PlanBuilder::new(0, 0);
    let num = b.primitive(TypeKind::Number);
    let mut ty = num;
    for level in 0..20 {
        ty = b.record(&format!("Node{level}"), &[("left", ty), ("right", ty)]);
    }
    let opt_dag = b.option(ty);
    let dag_source = b.source("dagFetch", &[opt_dag, opt_dag], opt_dag);
    b.fetch(
        dag_source,
        "POST",
        "https://api.example.test/dag",
        "https://api.example.test",
        &["first", "second"],
        &[],
        "json",
        "",
        "",
    );

    // 2. Descending field record encoded via `declared_request` matches ascending field order.
    let field_count = 64usize;
    let desc_names: Vec<String> = (0..field_count).rev().map(|i| format!("f{i:04}")).collect();
    let asc_names: Vec<String> = (0..field_count).map(|i| format!("f{i:04}")).collect();
    let desc_fields: Vec<(&str, _)> = desc_names.iter().map(|s| (s.as_str(), num)).collect();
    let asc_fields: Vec<(&str, _)> = asc_names.iter().map(|s| (s.as_str(), num)).collect();
    let desc_rec = b.record("DescPayload", &desc_fields);
    let asc_rec = b.record("AscPayload", &asc_fields);
    let desc_src = b.source("postDesc", &[desc_rec], num);
    let asc_src = b.source("postAsc", &[asc_rec], num);
    b.fetch(
        desc_src,
        "POST",
        "https://api.example.test/payload",
        "https://api.example.test",
        &["payload"],
        &[],
        "json",
        "",
        "",
    );
    b.fetch(
        asc_src,
        "POST",
        "https://api.example.test/payload",
        "https://api.example.test",
        &["payload"],
        &[],
        "json",
        "",
        "",
    );
    let plan = b.finish().expect("valid plan");

    let dag_req = declared_request(
        &plan,
        "dagFetch",
        &[Value::Option(None), Value::Option(None)],
        |_| None,
    )
    .expect("DAG fetch request prepares without exponential blowup");
    assert_eq!(
        std::str::from_utf8(&dag_req.body).unwrap(),
        r#"{"first":null,"second":null}"#
    );

    let desc_arg = Value::record(
        (0..field_count)
            .rev()
            .map(|i| Value::Number(i as f64))
            .collect(),
    );
    let asc_arg = Value::record((0..field_count).map(|i| Value::Number(i as f64)).collect());
    let desc_req = declared_request(&plan, "postDesc", &[desc_arg], |_| None).unwrap();
    let asc_req = declared_request(&plan, "postAsc", &[asc_arg], |_| None).unwrap();
    assert_eq!(desc_req.body, asc_req.body);
}
