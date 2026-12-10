//! Hostless verification of `CoreEngine` `KeptAnswers` (`LLP 1240.002` D4, `LLP 1162.000` D2).
use super::*;
use crate::failure_tests::test_host;

const KEPT_NOTES: &str = r#"routes nav:
  home "/"
  item "/item/:id"

type Note = {
  title: string,
}

source loadNote(id: string) -> Note:
  url "https://notes.example/notes/{id}"

component App:
  state clicks = 0
  resource note = loadNote(top(nav).params.id) as shape Note else empty(title="loading") keep
  action bump():
    clicks = clicks + 1
  view:
    view:
      text note.title
      text pending(note) ? "pending" : "ready"
      text current(note) ? "current" : "stale"
      button clicks.toString() press=bump
"#;

fn apply_and_texts(
    engine: &mut CoreEngine,
    scene: &mut exact_scene::Snapshot,
) -> (Vec<String>, Vec<u32>) {
    let rev = engine.take_revision().unwrap().expect("revision");
    scene.apply(&rev).expect("apply revision");
    engine.acknowledge(Acknowledgement::new(
        rev.header.session,
        rev.header.revision,
        rev.header.generation,
    ));
    let tables = scene.tables();
    let texts: Vec<String> = tables
        .sides
        .texts
        .values()
        .map(|(_, s)| s.clone())
        .collect();
    let interactive: Vec<u32> = tables
        .items
        .iter()
        .filter(|i| i.node.flags & exact_scene::flag::PRESSABLE != 0)
        .map(|i| i.node.node)
        .collect();
    (texts, interactive)
}

#[test]
fn core_kept_first_frame_round_trip_and_invariants_1240_002() {
    let plan = contract::compile(KEPT_NOTES).expect("compile kept plan");
    let vp = Viewport {
        width: 390.,
        height: 844.,
        font: 16.,
    };

    // Session A: boots cold -> placeholder -> delivers live response -> produces kept image.
    let mut a = CoreEngine::new(&plan, 1, test_host(vp)).unwrap();
    let mut scene_a = exact_scene::Snapshot::default();
    assert_eq!(a.open("/item/42").unwrap(), "/item/42");
    assert_eq!(
        a.take_kept(),
        None,
        "no kept image before live answer lands"
    );
    let (cold_texts, _) = apply_and_texts(&mut a, &mut scene_a);
    assert!(cold_texts.iter().any(|t| t == "loading"), "{cold_texts:?}");
    assert!(cold_texts.iter().any(|t| t == "pending"), "{cold_texts:?}");
    assert!(cold_texts.iter().any(|t| t == "stale"), "{cold_texts:?}");

    let work_a = a.take_work();
    assert_eq!(work_a.len(), 1);
    assert_eq!(work_a[0].url, "https://notes.example/notes/42");

    // A `Cache-Control: no-store` response must NEVER be kept (LLP 1240.002 D4).
    let mut a_nostore = CoreEngine::new(&plan, 2, test_host(vp)).unwrap();
    a_nostore.open("/item/42").unwrap();
    let w_ns = a_nostore.take_work();
    assert_eq!(
        a_nostore.deliver(
            &w_ns[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Cache-Control".into(), "private, no-store".into())],
                body: br#"{"title":"secret"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    assert_eq!(
        a_nostore.take_kept(),
        None,
        "Cache-Control: no-store must never produce a kept image"
    );

    // Normal cacheable reply on Session A -> kept image emitted once.
    assert_eq!(
        a.deliver(
            &work_a[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Cache-Control".into(), "max-age=60".into())],
                body: br#"{"title":"Hello Kept"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let image = a.take_kept().expect("kept image emitted after live answer");
    assert!(!image.is_empty());
    // Cost law: calling take_kept again or committing an unrelated turn produces None (0 bytes).
    assert_eq!(
        a.take_kept(),
        None,
        "second take_kept without change is None"
    );
    let (_, interactive) = apply_and_texts(&mut a, &mut scene_a);
    let bump_node = *interactive.first().expect("interactive bump");
    a.post(Event::Press { node: bump_node });
    assert_eq!(a.run(), Verdict::Accepted);
    assert_eq!(
        a.take_kept(),
        None,
        "unrelated state turn must encode 0 kept bytes"
    );

    // Session B: boots offline with Session A's image at commit 0!
    let mut b = CoreEngine::new(&plan, 3, test_host(vp)).unwrap();
    let mut scene_b = exact_scene::Snapshot::default();
    assert_eq!(b.open_kept("/item/42", &image).unwrap(), "/item/42");
    // Already-open session must refuse open_kept with fix "call open".
    let reopened = b.open_kept("/item/42", &image).unwrap_err();
    assert_eq!(reopened.fix, "call open");

    // Commit 0 renders Session A's kept value while pending == true and current == false.
    let (kept_texts, _) = apply_and_texts(&mut b, &mut scene_b);
    assert!(
        kept_texts.iter().any(|t| t == "Hello Kept"),
        "commit 0 must show kept answer: {kept_texts:?}"
    );
    assert!(
        kept_texts.iter().any(|t| t == "pending"),
        "commit 0 must still be pending live refresh: {kept_texts:?}"
    );
    assert!(
        kept_texts.iter().any(|t| t == "stale"),
        "commit 0 must mark current(note) == false until live reply lands: {kept_texts:?}"
    );
    assert_eq!(b.take_kept(), None, "unmodified boot image is not dirty");

    // Live refresh is still issued and updates commit 1 to fresh answer + current == true.
    let work_b = b.take_work();
    assert_eq!(work_b.len(), 1);
    assert_eq!(
        b.deliver(
            &work_b[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: br#"{"title":"Fresh Answer"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let (fresh_texts, _) = apply_and_texts(&mut b, &mut scene_b);
    assert!(
        fresh_texts.iter().any(|t| t == "Fresh Answer"),
        "{fresh_texts:?}"
    );
    assert!(fresh_texts.iter().any(|t| t == "ready"), "{fresh_texts:?}");
    assert!(
        fresh_texts.iter().any(|t| t == "current"),
        "{fresh_texts:?}"
    );
    assert!(
        b.take_kept().is_some(),
        "updated fresh answer dirties kept image"
    );

    // Session C: different route (/item/99) must NOT show /item/42's kept value.
    let mut c = CoreEngine::new(&plan, 4, test_host(vp)).unwrap();
    let mut scene_c = exact_scene::Snapshot::default();
    assert_eq!(c.open_kept("/item/99", &image).unwrap(), "/item/99");
    let (wrong_route, _) = apply_and_texts(&mut c, &mut scene_c);
    assert!(
        wrong_route.iter().any(|t| t == "loading"),
        "different request key must fall back to placeholder: {wrong_route:?}"
    );

    // Session D: corrupt bytes must NEVER refuse a boot that open() accepts.
    let mut d = CoreEngine::new(&plan, 5, test_host(vp)).unwrap();
    let mut scene_d = exact_scene::Snapshot::default();
    assert_eq!(
        d.open_kept("/item/42", b"CORRUPT_EXKP").unwrap(),
        "/item/42"
    );
    let (corrupt_texts, _) = apply_and_texts(&mut d, &mut scene_d);
    assert!(
        corrupt_texts.iter().any(|t| t == "loading"),
        "{corrupt_texts:?}"
    );
}

const ACCOUNT_KEPT_SECRET: &str = r#"type Note = {
  id: string,
  title: string,
}

type Account = {
  state: string,
  subject: string,
  error: string,
}

type Profile = {
  subject: string,
}

source whoAmI() -> Profile:
  url "http://127.0.0.1:8787/api/me"
  header "Authorization" "Bearer {secret:auth.access_token}"

collection notes: Note key id origin:
  order (id)
  partition account keep-sealed

component App:
  resource account = exactAccount() as shape Account
  resource profile = whoAmI() when account.state == "signed-in" as shape Profile else empty(subject="placeholder") keep
  view:
    column:
      text profile.subject
      text pending(profile) ? "pending" : "ready"
      text current(profile) ? "current" : "stale"
      list virtualized=true height=384 estimated-item-height=48:
        for n in notes:
          row height=48:
            text n.title
"#;

#[test]
fn account_keyed_secret_keep_isolates_accounts_and_refuses_unscoped_sessions_1172_009() {
    let dir = std::env::temp_dir().join(format!("exact_kept_acct_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../contract/tests/fixtures/account/app.json"),
    )
    .unwrap();
    std::fs::write(dir.join("app.json"), &manifest).unwrap();
    let app_path = dir.join("app.contract");
    std::fs::write(&app_path, ACCOUNT_KEPT_SECRET).unwrap();
    let compiled = contract::compile_path_collection_mapped(&app_path)
        .expect("compile account kept secret plan");
    let plan = compiled.plan.plan().clone();
    let _ = std::fs::remove_dir_all(&dir);
    let vp = Viewport {
        width: 390.,
        height: 844.,
        font: 16.,
    };
    let answer_account = |engine: &mut CoreEngine, state: &str, subject: &str| {
        let calls = engine.take_calls();
        let call = calls
            .iter()
            .find(|c| c.source == "exactAccount")
            .expect("exactAccount call");
        let val = exact_plan::Value::record(vec![
            exact_plan::Value::str(state),
            exact_plan::Value::str(subject),
            exact_plan::Value::str(""),
        ]);
        assert_eq!(
            engine.deliver(&call.capability, Reply::Called(Ok(val.to_bytes()))),
            Verdict::Accepted
        );
    };

    // 1. Unscoped open() MUST NOT record a secret-bearing resource even after live answer!
    let mut unscoped = CoreEngine::new_with_accounts(&plan, 10, test_host(vp)).unwrap();
    unscoped.open("/").unwrap();
    answer_account(&mut unscoped, "signed-in", "alice");
    let work = unscoped.take_work();
    assert_eq!(work.len(), 1);
    assert_eq!(
        unscoped.deliver(
            &work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: br#"{"subject":"alice"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    assert_eq!(
        unscoped.take_kept(),
        None,
        "secret-bearing keep resource must NEVER emit a kept image without an account key"
    );

    // 2. Account Alice opens with open_kept_for_account -> records EXKP v2 image scoped to Alice.
    let mut alice_1 = CoreEngine::new_with_accounts(&plan, 11, test_host(vp)).unwrap();
    alice_1
        .open_kept_for_account("/", "acct-alice", &[])
        .unwrap();
    answer_account(&mut alice_1, "signed-in", "alice");
    let work = alice_1.take_work();
    assert_eq!(work.len(), 1);
    // Cache-Control: no-store must still be respected for account-scoped kept resources.
    let mut alice_ns = CoreEngine::new_with_accounts(&plan, 12, test_host(vp)).unwrap();
    alice_ns
        .open_kept_for_account("/", "acct-alice", &[])
        .unwrap();
    answer_account(&mut alice_ns, "signed-in", "alice");
    let w_ns = alice_ns.take_work();
    assert_eq!(
        alice_ns.deliver(
            &w_ns[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Cache-Control".into(), "private, no-store".into())],
                body: br#"{"subject":"alice"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    assert_eq!(
        alice_ns.take_kept(),
        None,
        "Cache-Control: no-store must not keep secret resource"
    );

    assert_eq!(
        alice_1.deliver(
            &work[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Cache-Control".into(), "private, max-age=60".into())],
                body: br#"{"subject":"alice"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let alice_image = alice_1
        .take_kept()
        .expect("account-scoped EXKP v2 image emitted for Alice");

    // 3. Alice relaunches offline: once exactAccount answers signed-in, profile hydrates
    //    immediately from Alice's EXKP v2 image with pending=true, current=false (zero network).
    let mut alice_2 = CoreEngine::new_with_accounts(&plan, 13, test_host(vp)).unwrap();
    let mut scene_a2 = exact_scene::Snapshot::default();
    alice_2
        .open_kept_for_account("/", "acct-alice", &alice_image)
        .unwrap();
    let _ = apply_and_texts(&mut alice_2, &mut scene_a2);
    answer_account(&mut alice_2, "signed-in", "alice");
    let (hydrated_texts, _) = apply_and_texts(&mut alice_2, &mut scene_a2);
    assert!(
        hydrated_texts.iter().any(|t| t == "alice"),
        "Alice must hydrate kept profile before whoAmI answers: {hydrated_texts:?}"
    );
    assert!(
        hydrated_texts.iter().any(|t| t == "pending"),
        "kept profile must remain pending until live refresh lands: {hydrated_texts:?}"
    );
    assert!(
        hydrated_texts.iter().any(|t| t == "stale"),
        "kept profile must remain current==false until live refresh lands: {hydrated_texts:?}"
    );
    assert_eq!(alice_2.take_work().len(), 1, "live refresh still requested");

    // 4. W1 cross-account isolation seed: supplying Alice's raw EXKP v2 bytes to Bob's session
    //    MUST fail closed (Bob sees placeholder, never Alice's profile).
    let mut bob = CoreEngine::new_with_accounts(&plan, 14, test_host(vp)).unwrap();
    let mut scene_bob = exact_scene::Snapshot::default();
    bob.open_kept_for_account("/", "acct-bob", &alice_image)
        .unwrap();
    let _ = apply_and_texts(&mut bob, &mut scene_bob);
    answer_account(&mut bob, "signed-in", "bob");
    let (bob_texts, _) = apply_and_texts(&mut bob, &mut scene_bob);
    assert!(
        !bob_texts.iter().any(|t| t == "alice"),
        "Bob must NEVER see Alice's kept secret answer: {bob_texts:?}"
    );
    assert!(
        bob_texts.iter().any(|t| t == "placeholder"),
        "Bob must fall back to placeholder: {bob_texts:?}"
    );

    // 5. W1 unscoped decode seed: open_kept (v1) refuses Alice's v2 bytes cleanly.
    let mut public = CoreEngine::new_with_accounts(&plan, 15, test_host(vp)).unwrap();
    let mut scene_pub = exact_scene::Snapshot::default();
    public.open_kept("/", &alice_image).unwrap();
    let _ = apply_and_texts(&mut public, &mut scene_pub);
    answer_account(&mut public, "signed-in", "alice");
    let (pub_texts, _) = apply_and_texts(&mut public, &mut scene_pub);
    assert!(
        !pub_texts.iter().any(|t| t == "alice"),
        "unscoped open_kept must refuse EXKP v2 account image: {pub_texts:?}"
    );
}

#[test]
fn kept_conditional_304_promotes_current_zero_rewrite_and_scrubs_vary_star_or_no_store_1240_004() {
    let plan = contract::compile(KEPT_NOTES).expect("compile kept plan");
    let vp = Viewport {
        width: 390.,
        height: 844.,
        font: 16.,
    };

    // 1. Session A fetches live answer with ETag + Last-Modified -> persisted in EXKP v3.
    let mut a = CoreEngine::new(&plan, 20, test_host(vp)).unwrap();
    a.open("/item/42").unwrap();
    let work_a = a.take_work();
    assert_eq!(work_a.len(), 1);
    assert!(work_a[0].cacheable, "GET work must be marked cacheable");
    assert_eq!(
        a.deliver(
            &work_a[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![
                    ("Cache-Control".into(), "max-age=60".into()),
                    ("ETag".into(), "\"v1\"".into()),
                    (
                        "Last-Modified".into(),
                        "Thu, 10 Dec 2026 00:00:00 GMT".into()
                    ),
                ],
                body: br#"{"title":"Kept Title"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let image = a.take_kept().expect("EXKP v3 image with validators");

    // W1 seed: Vary: * must refuse keeping AND scrub any previously stored entry!
    let mut vary_engine = CoreEngine::new(&plan, 21, test_host(vp)).unwrap();
    vary_engine.open_kept("/item/42", &image).unwrap();
    let w_v = vary_engine.take_work();
    assert_eq!(
        vary_engine.deliver(
            &w_v[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("Vary".into(), "*".into())],
                body: br#"{"title":"No Keep"}"#.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    let scrubbed = vary_engine
        .take_kept()
        .expect("Vary: * must emit scrubbed kept image removing stale entry");
    let decoded_scrubbed =
        exact_core_plan::kept::KeptImage::decode(&plan, &scrubbed).expect("valid empty EXKP");
    assert!(
        decoded_scrubbed.entries.is_empty(),
        "stale entry must be scrubbed on Vary: *"
    );

    // 2. Session B boots with Session A's image -> initial refresh carries If-None-Match &
    //    If-Modified-Since -> 304 Not Modified promotes current == true with 0 JSON decode
    //    and 0 dirty disk rewrite when validators are unchanged!
    let mut b = CoreEngine::new(&plan, 22, test_host(vp)).unwrap();
    let mut scene_b = exact_scene::Snapshot::default();
    b.open_kept("/item/42", &image).unwrap();
    let (commit0, _) = apply_and_texts(&mut b, &mut scene_b);
    assert!(commit0.iter().any(|t| t == "Kept Title"));
    assert!(commit0.iter().any(|t| t == "pending"));
    assert!(commit0.iter().any(|t| t == "stale"));

    let work_b = b.take_work();
    assert_eq!(work_b.len(), 1);
    assert!(
        work_b[0]
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("if-none-match") && v == "\"v1\""),
        "relaunch refresh must attach If-None-Match: {:?}",
        work_b[0].headers
    );
    assert!(
        work_b[0].headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("if-modified-since") && v == "Thu, 10 Dec 2026 00:00:00 GMT"
        }),
        "relaunch refresh must attach If-Modified-Since: {:?}",
        work_b[0].headers
    );

    // Deliver 0-byte 304 Not Modified with identical ETag -> promotes current == true, 0 dirty!
    assert_eq!(
        b.deliver(
            &work_b[0].capability,
            Reply::Response {
                status: 304,
                headers: vec![("ETag".into(), "\"v1\"".into())],
                body: Vec::new(),
            }
        ),
        Verdict::Accepted
    );
    let (commit1, _) = apply_and_texts(&mut b, &mut scene_b);
    assert!(commit1.iter().any(|t| t == "Kept Title"), "{commit1:?}");
    assert!(commit1.iter().any(|t| t == "ready"), "{commit1:?}");
    assert!(
        commit1.iter().any(|t| t == "current"),
        "304 must promote current(note) == true: {commit1:?}"
    );
    assert_eq!(
        b.take_kept(),
        None,
        "identical 304 must produce 0 dirty bytes (P1)"
    );

    // 3. 304 with Cache-Control: no-store promotes current == true AND scrubs disk entry!
    let mut c = CoreEngine::new(&plan, 23, test_host(vp)).unwrap();
    let mut scene_c = exact_scene::Snapshot::default();
    c.open_kept("/item/42", &image).unwrap();
    let _ = apply_and_texts(&mut c, &mut scene_c);
    let work_c = c.take_work();
    assert_eq!(
        c.deliver(
            &work_c[0].capability,
            Reply::Response {
                status: 304,
                headers: vec![("Cache-Control".into(), "no-store".into())],
                body: Vec::new(),
            }
        ),
        Verdict::Accepted
    );
    let (c_texts, _) = apply_and_texts(&mut c, &mut scene_c);
    assert!(c_texts.iter().any(|t| t == "Kept Title"));
    assert!(c_texts.iter().any(|t| t == "current"));
    let scrubbed_304 = c
        .take_kept()
        .expect("304 with no-store must scrub kept image");
    assert!(
        exact_core_plan::kept::KeptImage::decode(&plan, &scrubbed_304)
            .unwrap()
            .entries
            .is_empty()
    );

    // 4. W1 seed: unexpected 304 on cold boot (without kept validator) fails cleanly!
    let mut cold = CoreEngine::new(&plan, 24, test_host(vp)).unwrap();
    let mut scene_cold = exact_scene::Snapshot::default();
    cold.open("/item/42").unwrap();
    let _ = apply_and_texts(&mut cold, &mut scene_cold);
    let w_cold = cold.take_work();
    assert!(
        !w_cold[0]
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("if-none-match")),
        "cold boot without kept image must not attach If-None-Match"
    );
    assert_eq!(
        cold.deliver(
            &w_cold[0].capability,
            Reply::Response {
                status: 304,
                headers: vec![],
                body: Vec::new(),
            }
        ),
        Verdict::Accepted
    );
    let (cold_texts, _) = apply_and_texts(&mut cold, &mut scene_cold);
    assert!(
        cold_texts.iter().any(|t| t == "stale"),
        "unexpected 304 must fail cleanly rather than promoting current: {cold_texts:?}"
    );

    // 5. W1 seed: control characters in ETag/Last-Modified are rejected fail-closed.
    assert_eq!(
        exact_core_plan::kept::valid_validator("\"bad\r\nX-Inject: 1\""),
        None
    );
    assert_eq!(
        exact_core_plan::kept::valid_validator("\"good-etag\"").as_deref(),
        Some("\"good-etag\"")
    );

    // 6. Verify GraphQL read-only POST in apps/shop sets Work.cacheable == true while
    //    mutations remain cacheable == false.
    let shop_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/shop/app.contract");
    let shop_plan = contract::compile_path(&shop_path).unwrap();
    let mut shop = CoreEngine::new(&shop_plan, 25, test_host(vp)).unwrap();
    shop.open("/").unwrap();
    let shop_work = shop.take_work();
    assert_eq!(shop_work.len(), 1);
    assert_eq!(shop_work[0].method, "POST");
    assert!(
        shop_work[0].cacheable,
        "apps/shop read-only GraphQL POST homeRaw must set Work.cacheable == true"
    );
}
