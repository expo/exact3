//! End-to-end hostless multi-window, adaptive split projection, typed `WindowIntent`,
//! cross-window `auth-fence`, fenced `NavSnapshot`, and atomic `Event::DismissModal`
//! verification for `LLP 1212.000` (D1–D4, W1 seeded-failure checks).

use exact_core_engine::{CoreEngine, ExactApp, HostInputs, NavSnapshot};
use exact_core_plan::StyleColumn as Column;
use exact_engine_api::{
    Acknowledgement, Answered, Engine, Event, Metrics, Question, Reply, StyledPlatform, Verdict,
    Viewport, WindowIntent,
};
use exact_plan::Plan;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct FixedPlatform;
impl StyledPlatform for FixedPlatform {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let chars: usize = r.runs.iter().map(|run| run.text.chars().count()).sum();
        Metrics::new(chars as f32 * size * 0.5, size * 1.2, size * 0.8)
    }
}

fn host(width: f32) -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width,
            height: 800.0,
            font: 16.0,
        },
        platform: Box::new(FixedPlatform),
        column: Column::Web,
    }
}

fn find_node(engine: &mut CoreEngine, test_id: &str) -> u32 {
    match engine
        .sync(Question::Find {
            test_id: test_id.into(),
        })
        .expect("find sync succeeds")
    {
        Answered::Node(Some(id)) => id,
        other => panic!("expected node `{test_id}`, got {other:?}"),
    }
}

fn apply_entries(live: &mut exact_scene::Snapshot, rev: &exact_scene::Revision) {
    live.apply(rev).expect("snapshot applies revision");
}

fn sorted_entries(live: &exact_scene::Snapshot) -> Vec<exact_scene::Entry> {
    live.entries().into_iter().map(|(e, _)| *e).collect()
}

fn take_and_ack(engine: &mut CoreEngine) -> exact_scene::Revision {
    let rev = engine
        .take_revision()
        .expect("take_revision ok")
        .expect("expected revision");
    let ack = Acknowledgement::new(
        rev.header.session,
        rev.header.revision,
        rev.header.generation,
    );
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    rev
}

#[test]
fn window_focus_samples_only_its_own_subscribed_page() {
    const SOURCE: &str = r#"
type Page = { hasFocus: bool, onLine: bool }
component App:
  resource page = exactPage() as shape Page
  view:
    text(page.hasFocus ? "Key" : "Inactive", testId="state")
"#;
    fn app(source: &str) -> Arc<ExactApp> {
        ExactApp::new(Plan::decode(&contract::compile(source).unwrap().encode()).unwrap())
    }
    fn text(window: &mut CoreEngine) -> String {
        let node = find_node(window, "state");
        let Answered::Texts(values) = window.sync(Question::Text { node }).unwrap() else {
            panic!("missing window state");
        };
        values.join("")
    }
    let shared = app(SOURCE);
    let mut first = CoreEngine::new(shared.plan(), 1, host(600.0)).unwrap();
    let mut second = CoreEngine::new(shared.plan(), 2, host(600.0)).unwrap();
    first.attach_app(shared.clone(), true, || {});
    second.attach_app(shared.clone(), false, || {});
    assert_eq!(second.set_window_focus(false), Verdict::Accepted);
    for window in [&mut first, &mut second] {
        window.open("/").unwrap();
        take_and_ack(window);
    }
    assert_eq!(text(&mut first), "Key");
    assert_eq!(text(&mut second), "Inactive");
    for focused in [false, true, false] {
        assert_eq!(first.set_window_focus(focused), Verdict::Accepted);
        let revision = take_and_ack(&mut first);
        assert_eq!(revision.header.whole, 0);
        assert_eq!(text(&mut first), if focused { "Key" } else { "Inactive" });
        assert_eq!(first.set_window_focus(focused), Verdict::Accepted);
        assert!(first.take_revision().unwrap().is_none());
        assert!(second.take_revision().unwrap().is_none());
    }
    assert_eq!(second.set_window_focus(true), Verdict::Accepted);
    take_and_ack(&mut second);
    assert_eq!(text(&mut first), "Inactive");
    assert_eq!(text(&mut second), "Key");

    // A page without the field never subscribes, even with a live exactPage row.
    let unread = app(&SOURCE
        .replace("hasFocus: bool, ", "")
        .replace("page.hasFocus", "page.onLine"));
    let mut idle = CoreEngine::new(unread.plan(), 3, host(600.0)).unwrap();
    idle.open("/").unwrap();
    take_and_ack(&mut idle);
    assert_eq!(idle.set_window_focus(false), Verdict::Accepted);
    assert_eq!(idle.set_window_page(false, true, 2), Verdict::Accepted);
    assert!(idle.take_revision().unwrap().is_none());
    assert_eq!(text(&mut idle), "Key");

    // A kept page cannot be key. A new count can be the first update after
    // a full queue. Replaying that sample must not count a second restore.
    let observed = app(r#"
type Page = { visibilityState: string, persisted: bool, restores: number, hasFocus: bool }
component App:
  resource page = exactPage() as shape Page
  view:
    text(`${page.visibilityState} ${page.persisted ? "kept" : "live"} ${page.restores} ${page.hasFocus ? "key" : "idle"}`, testId="state")
"#);
    let mut window = CoreEngine::new(observed.plan(), 4, host(600.0)).unwrap();
    assert_eq!(window.set_window_page(true, true, 0), Verdict::Accepted);
    window.open("/").unwrap();
    take_and_ack(&mut window);
    assert_eq!(text(&mut window), "hidden kept 0 idle");
    for (kept, count, expected) in [
        (false, 1, "visible live 1 key"),
        (false, 4, "visible live 4 key"),
        (true, u16::MAX, "hidden kept 65535 idle"),
        (false, 0, "visible live 0 key"),
    ] {
        assert_eq!(window.set_window_page(true, kept, count), Verdict::Accepted);
        take_and_ack(&mut window);
        assert_eq!(text(&mut window), expected);
        assert_eq!(window.set_window_page(true, kept, count), Verdict::Accepted);
        assert!(window.take_revision().unwrap().is_none());
    }
}

const SPLIT_AND_WINDOW_APP: &str = r#"
routes nav
  folders "/" split FoldersList width=240 minWidth=600 empty=NoFolder
    folder "/folders/:fid: uint" split NotesList width=300 minWidth=960 empty=NoNote
      note "/folders/:fid: uint/notes/:id: uint" ?edit: bool = false NoteDetail window=reuse
    compose "/compose" modal Compose
  notfound NotFound

component App
  action openModal
    nav = push(nav, path("compose"))
  action pushInsideModal
    nav = push(nav, path("note", 1, 9))
  action popOutNote
    openWindow(path("note", 1, 2))
  action popOutFresh
    openWindow(path("note", 1, 2), reuse=false)
  action resetLocal
    nav = reset(nav, "/")
  provide
    openModal = openModal
    pushInsideModal = pushInsideModal
    popOutNote = popOutNote
    popOutFresh = popOutFresh
    resetLocal = resetLocal
  view
    main navigationKey=`${top(nav).id}` width="100%" height="100%"
      outlet

component FoldersList
  inject
    openModal: action
    popOutNote: action
    popOutFresh: action
    resetLocal: action
  view
    column
      text "Folders"
      button press=openModal testId="open-modal"
        text "Compose"
      button press=popOutNote testId="pop-out"
        text "Pop Out"
      button press=popOutFresh testId="pop-out-fresh"
        text "Pop Out Fresh"
      button press=resetLocal testId="reset-local"
        text "Reset Local"

component NotesList
  props
    fid: number
  view
    text `Folder ${fid}`

component NoteDetail
  props
    fid: number
    id: number
  inject
    popOutNote: action
  view
    column
      text `Note ${fid}/${id}`
      button press=popOutNote testId="detail-pop-out"
        text "Open in Window"

component Compose
  inject
    pushInsideModal: action
  view
    column
      text "Compose"
      button press=pushInsideModal testId="push-in-modal"
        text "Push Inside"

component NoFolder
  view
    text "Select a folder"

component NoNote
  view
    text "Select a note"

component NotFound
  props
    url: string
  view
    text url
"#;

#[test]
fn adaptive_split_reprojects_columns_across_min_widths_and_foldable_without_visit_id_churn() {
    let plan = contract::compile(SPLIT_AND_WINDOW_APP).expect("compiles");
    let decoded = Plan::decode(&plan.encode()).expect("decodes");
    let app = ExactApp::new(decoded);

    let mut engine = CoreEngine::new(app.plan(), 1, host(390.0)).expect("engine");
    engine.attach_app(app.clone(), true, || {});
    engine
        .open("/folders/1/notes/2?edit=true#sec")
        .expect("open deep 3-pane path");

    // Canonical targetContentIdentifier strips non-identity `?edit=true` and `#sec`.
    assert_eq!(
        engine.target_content_identifier().as_deref(),
        Some("exact:entity:note:/folders/1/notes/2")
    );
    assert_eq!(
        app.find_window_by_target("exact:entity:note:/folders/1/notes/2"),
        Some(1)
    );

    let mut live = exact_scene::Snapshot::default();
    let rev_compact = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_compact);
    let compact = sorted_entries(&live);
    assert_eq!(compact.len(), 3);
    let visit_ids: Vec<u64> = compact.iter().map(|e| e.visit).collect();
    let outlets: Vec<u32> = compact.iter().map(|e| e.outlet).collect();
    // `Entry.outlet` stays the real scene container NodeId (nonzero), distinct from `Entry.column`.
    assert!(outlets.iter().all(|&o| o != 0));
    assert_eq!(
        compact.iter().map(|e| e.column).collect::<Vec<_>>(),
        vec![0, 0, 0]
    );

    // Resize to 720px (>= 600, < 960): 2 columns (0, 1, 1), identical VisitIds!
    assert_eq!(engine.resize(host(720.0).viewport), Verdict::Accepted);
    let rev_two = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_two);
    let two = sorted_entries(&live);
    assert_eq!(two.iter().map(|e| e.visit).collect::<Vec<_>>(), visit_ids);
    assert_eq!(
        two.iter().map(|e| e.column).collect::<Vec<_>>(),
        vec![0, 1, 1]
    );

    // Resize to 1024px (>= 960): 3 columns (0, 1, 2), identical VisitIds!
    assert_eq!(engine.resize(host(1024.0).viewport), Verdict::Accepted);
    let rev_three = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_three);
    let three = sorted_entries(&live);
    assert_eq!(three.iter().map(|e| e.visit).collect::<Vec<_>>(), visit_ids);
    assert_eq!(
        three.iter().map(|e| e.column).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );

    // Resize back to 560px (< 600) and toggle dual-screen foldable posture: opens splits again!
    assert_eq!(engine.resize(host(560.0).viewport), Verdict::Accepted);
    let rev_narrow = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_narrow);
    let narrow = sorted_entries(&live);
    assert_eq!(
        narrow.iter().map(|e| e.column).collect::<Vec<_>>(),
        vec![0, 0, 0]
    );
    engine.set_dual_screen(true);
    let rev_fold = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_fold);
    let fold = sorted_entries(&live);
    assert_eq!(
        fold.iter().map(|e| e.column).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(fold.iter().map(|e| e.visit).collect::<Vec<_>>(), visit_ids);
}

#[test]
fn open_window_drains_once_non_auth_reset_spares_siblings_and_dismiss_modal_is_atomic() {
    let plan = contract::compile(SPLIT_AND_WINDOW_APP).expect("compiles");
    let app = ExactApp::new(Plan::decode(&plan.encode()).expect("decodes"));

    let wakes_b = Arc::new(AtomicUsize::new(0));
    let wakes_b_cb = wakes_b.clone();

    let mut win_a = CoreEngine::new(app.plan(), 1, host(1024.0)).expect("win_a");
    win_a.attach_app(app.clone(), true, || {});
    win_a.open("/").expect("open A");
    let mut live_a = exact_scene::Snapshot::default();
    let rev_a0 = take_and_ack(&mut win_a);
    apply_entries(&mut live_a, &rev_a0);

    let mut win_b = CoreEngine::new(app.plan(), 2, host(1024.0)).expect("win_b");
    win_b.attach_app(app.clone(), false, move || {
        wakes_b_cb.fetch_add(1, Ordering::SeqCst);
    });
    win_b.open("/folders/1/notes/2").expect("open B");
    let _ = take_and_ack(&mut win_b);

    // Press `pop-out` -> commit-drained WindowIntent::Open with canonical entity target_id.
    let pop_btn = find_node(&mut win_a, "pop-out");
    assert_eq!(win_a.post(Event::Press { node: pop_btn }), Verdict::Queued);
    assert_eq!(win_a.run(), Verdict::Accepted);
    let intents = win_a.take_window_intents();
    assert_eq!(
        intents,
        vec![WindowIntent::Open {
            url: "/folders/1/notes/2".into(),
            target_id: Some("exact:entity:note:/folders/1/notes/2".into()),
            reuse: true,
            issued_epoch: 0,
        }]
    );
    // W1: draining again or taking scene revision NEVER double-fires the intent.
    assert!(win_a.take_window_intents().is_empty());
    // Navigating/opening in Window A performs ZERO wakes on Window B (P1).
    assert_eq!(wakes_b.load(Ordering::SeqCst), 0);

    // `openWindow(..., reuse=false)` explicitly disables reuse.
    let fresh_btn = find_node(&mut win_a, "pop-out-fresh");
    assert_eq!(
        win_a.post(Event::Press { node: fresh_btn }),
        Verdict::Queued
    );
    assert_eq!(win_a.run(), Verdict::Accepted);
    assert_eq!(
        win_a.take_window_intents(),
        vec![WindowIntent::Open {
            url: "/folders/1/notes/2".into(),
            target_id: None,
            reuse: false,
            issued_epoch: 0,
        }]
    );

    // W1: non-auth `reset` (plan has NO route_guards) MUST NOT wake or close sibling Window B.
    let reset_btn = find_node(&mut win_a, "reset-local");
    assert_eq!(
        win_a.post(Event::Press { node: reset_btn }),
        Verdict::Queued
    );
    assert_eq!(win_a.run(), Verdict::Accepted);
    let rev_reset = take_and_ack(&mut win_a);
    apply_entries(&mut live_a, &rev_reset);
    assert_eq!(app.auth_epoch(), 0);
    assert_eq!(wakes_b.load(Ordering::SeqCst), 0);
    assert!(!win_b.sync_auth_fence());
    assert!(win_b.take_window_intents().is_empty());

    // Atomic `Event::DismissModal` removes a 2-level modal stack in ONE turn.
    let modal_btn = find_node(&mut win_a, "open-modal");
    assert_eq!(
        win_a.post(Event::Press { node: modal_btn }),
        Verdict::Queued
    );
    assert_eq!(win_a.run(), Verdict::Accepted);
    let rev_modal = take_and_ack(&mut win_a);
    apply_entries(&mut live_a, &rev_modal);
    let modal_root = sorted_entries(&live_a)
        .iter()
        .find(|e| e.modal_group != 0)
        .expect("modal root")
        .visit;
    let inner_btn = find_node(&mut win_a, "push-in-modal");
    assert_eq!(
        win_a.post(Event::Press { node: inner_btn }),
        Verdict::Queued
    );
    assert_eq!(win_a.run(), Verdict::Accepted);
    let rev_deep = take_and_ack(&mut win_a);
    apply_entries(&mut live_a, &rev_deep);
    assert_eq!(sorted_entries(&live_a).len(), 3);
    assert_eq!(
        win_a.post(Event::DismissModal {
            modal_root_visit: modal_root
        }),
        Verdict::Queued
    );
    assert_eq!(win_a.run(), Verdict::Accepted);
    let rev_after = take_and_ack(&mut win_a);
    apply_entries(&mut live_a, &rev_after);
    let after = sorted_entries(&live_a);
    let real_after: Vec<_> = after
        .iter()
        .filter(|e| e.visit & exact_route::PLACEHOLDER_VISIT_BIT == 0)
        .collect();
    assert_eq!(real_after.len(), 1);
    assert_eq!(real_after[0].modal_group, 0);
    // Wide 1024px open split at depth 1 restores the active `empty=NoFolder` placeholder entry.
    let placeholders: Vec<_> = after
        .iter()
        .filter(|e| e.visit & exact_route::PLACEHOLDER_VISIT_BIT != 0)
        .collect();
    assert_eq!(placeholders.len(), 1);
    assert_eq!(placeholders[0].column, 1);
    assert_ne!(placeholders[0].node, 0);
}

const GUARDED_MULTI_WINDOW_APP: &str = r#"
type Item = {
  title: string,
}

source loadItem() -> Item:
  url "https://notes.example/item"

routes nav:
  home "/" Home:
    secret "/secret" Secret window=reuse:
      when signedIn else redirect login
  login "/login" Login
  notfound NotFound

component App:
  state signedIn = true
  resource item = loadItem() as shape Item else empty()
  action signOut:
    signedIn = false
    nav = reset(nav, "/login")
  action openSecretWindow:
    openWindow(path("secret"))
  provide:
    signOut = signOut
    openSecretWindow = openSecretWindow
    title = item.title
  view:
    main navigationKey=`${top(nav).id}` width="100%" height="100%":
      outlet

component Home:
  inject:
    signOut: action
    openSecretWindow: action
  view:
    column:
      text "Home"
      button press=signOut testId="sign-out":
        text "Sign Out"
      button press=openSecretWindow testId="open-secret":
        text "Open Secret"

component Secret:
  inject:
    title: string
  view:
    text `Secret ${title}`

component Login:
  view:
    text "Login"

component NotFound:
  props:
    url: string
  view:
    text url
"#;

#[test]
fn cross_window_auth_fence_rotates_replies_resets_siblings_without_deadlock_and_fences_snapshots() {
    let plan = contract::compile(GUARDED_MULTI_WINDOW_APP).expect("compiles");
    let app = ExactApp::new(Plan::decode(&plan.encode()).expect("decodes"));

    let mut win_a = CoreEngine::new(app.plan(), 10, host(900.0)).expect("win_a");
    win_a.attach_app(app.clone(), true, || {});
    win_a.open("/").expect("open A");
    let _ = take_and_ack(&mut win_a);

    let wakes_b = Arc::new(AtomicUsize::new(0));
    let wakes_b_cb = wakes_b.clone();
    let app_reentrant = app.clone();

    let mut win_b = CoreEngine::new(app.plan(), 20, host(900.0)).expect("win_b");
    // W1 deadlock check: waker re-enters ExactApp during broadcast (collect-unlock-wake MUST not deadlock).
    win_b.attach_app(app.clone(), false, move || {
        let _ = app_reentrant.auth_epoch();
        let _ = app_reentrant.find_window_by_target("exact:entity:secret:/secret");
        wakes_b_cb.fetch_add(1, Ordering::SeqCst);
    });
    win_b.open("/secret").expect("open B on guarded secret");
    let rev_b_before = take_and_ack(&mut win_b);
    let b_ids_before: Vec<u64> = rev_b_before.entries.iter().map(|e| e.visit).collect();

    // Capture a live pre-fence HTTP capability on Window B AND a pre-fence NavSnapshot.
    let pre_fence_work = win_b.take_work();
    assert_eq!(pre_fence_work.len(), 1);
    let stale_cap = pre_fence_work[0].capability.clone();
    let pre_fence_snap = win_b
        .export_nav_snapshot()
        .expect("export pre-fence snapshot");

    // Sign out in Window A via `reset(nav, "/login")` -> bumps auth_epoch and wakes Window B.
    let sign_out = find_node(&mut win_a, "sign-out");
    assert_eq!(win_a.post(Event::Press { node: sign_out }), Verdict::Queued);
    assert_eq!(win_a.run(), Verdict::Accepted);
    assert_eq!(app.auth_epoch(), 1);
    assert_eq!(wakes_b.load(Ordering::SeqCst), 1);

    // W1: Delivering pre-fence HTTP reply to Window B MUST fail with StaleGeneration
    // AND sync_auth_fence resets Window B to `/login` with strictly disjoint VisitIds!
    let deliver_verdict = win_b.deliver(
        &stale_cap,
        Reply::Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: br#"{"title":"Leaked"}"#.to_vec(),
        },
    );
    assert_eq!(deliver_verdict, Verdict::StaleGeneration);
    assert_eq!(win_b.url(), "/login");
    let rev_b_after = take_and_ack(&mut win_b);
    let b_ids_after: Vec<u64> = rev_b_after.entries.iter().map(|e| e.visit).collect();
    assert!(b_ids_after.iter().all(|id| !b_ids_before.contains(id)));

    // Secondary guarded Window B also receives internal WindowIntent::Close { force: true }.
    assert_eq!(
        win_b.take_window_intents(),
        vec![WindowIntent::Close {
            force: true,
            issued_epoch: 1,
        }]
    );

    // W1: Restoring the pre-fence NavSnapshot (stale auth_epoch == 0) MUST be refused!
    assert!(win_b.restore_nav_snapshot(&pre_fence_snap).is_err());
    assert_eq!(win_b.url(), "/login");

    // W1: Corrupted NavSnapshot (matching epoch, corrupted entry.id >= next) MUST be refused!
    let mut bad = NavSnapshot::decode(&pre_fence_snap).unwrap();
    bad.auth_epoch = 1;
    bad.router.next = 0;
    assert!(win_b.restore_nav_snapshot(&bad.encode().unwrap()).is_err());

    // Valid snapshot exported at current epoch restores cleanly.
    let fresh_snap = win_a.export_nav_snapshot().expect("export post-fence snap");
    let mut win_c = CoreEngine::new(app.plan(), 30, host(900.0)).expect("win_c");
    win_c.attach_app(app.clone(), true, || {});
    win_c.open("/").expect("open C");
    win_c
        .restore_nav_snapshot(&fresh_snap)
        .expect("fresh valid snapshot restores");
    assert_eq!(win_c.url(), "/login");
}

#[test]
fn settled_guards_hold_suppress_visit_fetches_and_evaluate_after_derives_and_replies_1212_001() {
    let src = r#"
type Session = {
  signedIn: bool,
}

type SecretDoc = {
  body: string,
}

source getSession() -> Session:
  url "https://notes.example/session"

source loadSecret() -> SecretDoc:
  url "https://notes.example/secret-doc"

routes nav pending=AuthSplash:
  home "/" Home:
    secret "/secret" Secret:
      when canEnter else redirect login
      child "/secret/child" Child
  login "/login" Login
  notfound NotFound

component App:
  state forceOut = false
  resource session = getSession() as shape Session else empty()
  derive canEnter = session.signedIn && !forceOut
  action kickOut:
    forceOut = true
  provide:
    kickOut = kickOut
  view:
    main navigationKey=`${top(nav).id}` width="100%" height="100%":
      outlet

component AuthSplash:
  view:
    text "Checking session..." testId="pending-splash"

component Home:
  view:
    text "Home"

component Secret:
  resource doc = loadSecret() as shape SecretDoc else empty()
  inject:
    kickOut: action
  view:
    column:
      text doc.body testId="secret-body"
      button press=kickOut testId="kick-out":
        text "Kick"

component Child:
  view:
    text "Secret Child" testId="secret-child"

component Login:
  view:
    text "Login" testId="login-screen"

component NotFound:
  props:
    url: string
  view:
    text url
"#;
    let plan = contract::compile(src).expect("settled guard app compiles");
    let app = ExactApp::new(Plan::decode(&plan.encode()).expect("decodes"));
    let mut engine = CoreEngine::new(app.plan(), 1, host(800.0)).expect("engine");
    engine.attach_app(app.clone(), true, || {});

    // 1. Cold open to `/secret/child` (inherits parent guard from `secret`!):
    //    `session` is unsettled -> MUST enter `Hold` (URL stays `/secret/child`,
    //    `pending-splash` renders, and ONLY `getSession` is called — 0 `loadSecret` calls!).
    let url = engine.open("/secret/child").expect("cold open");
    assert_eq!(url, "/secret/child", "Hold must not mutate Router URL");
    let _hold_rev = take_and_ack(&mut engine);
    // Pending splash is mounted; secret child is NOT mounted during Hold!
    let _splash = find_node(&mut engine, "pending-splash");
    assert!(matches!(
        engine.sync(Question::Find {
            test_id: "secret-child".into()
        }),
        Ok(Answered::Node(None))
    ));
    let work = engine.take_work();
    assert_eq!(
        work.len(),
        1,
        "only R(guard) getSession may fire during Hold"
    );
    assert!(work[0].url.contains("/session"), "got {}", work[0].url);

    // 2. Deliver `getSession -> { signedIn: true }`:
    //    Guard evaluates AFTER reply + derive `canEnter`, flips Hold -> Allow in place
    //    (same URL, mounts `secret-child`, and now fires `loadSecret`!).
    let cap = work[0].capability.clone();
    let deliver_ok = engine.deliver(
        &cap,
        Reply::Response {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: br#"{"signedIn":true}"#.to_vec(),
        },
    );
    assert_eq!(deliver_ok, Verdict::Accepted);
    assert_eq!(engine.url(), "/secret/child");
    let _ = take_and_ack(&mut engine);
    let _child = find_node(&mut engine, "secret-child");
    let after_work = engine.take_work();
    assert!(
        after_work.iter().any(|w| w.url.contains("/secret-doc")),
        "visit-owned resource fires once guard settles Allow: {after_work:?}"
    );

    // 3. Open a fresh session on `/secret` and settle `getSession -> { signedIn: false }`:
    //    Hold -> Redirect replaces/opens `/login` cleanly!
    let mut denied = CoreEngine::new(app.plan(), 2, host(800.0)).expect("denied");
    denied.attach_app(app.clone(), true, || {});
    assert_eq!(denied.open("/secret").unwrap(), "/secret");
    let _ = take_and_ack(&mut denied);
    let dwork = denied.take_work();
    assert_eq!(dwork.len(), 1);
    assert!(dwork[0].url.contains("/session"));
    assert_eq!(
        denied.deliver(
            &dwork[0].capability,
            Reply::Response {
                status: 200,
                headers: vec![("content-type".into(), "application/json".into())],
                body: br#"{"signedIn":false}"#.to_vec(),
            },
        ),
        Verdict::Accepted
    );
    assert_eq!(denied.url(), "/login");
}

#[test]
fn link_window_and_target_blank_emit_window_intent_on_native_navigate_1212_002() {
    let src = r#"
routes nav
  home "/" Home
    note "/notes/:id: uint" Note window=reuse
  notfound NotFound

component App
  view
    main navigationKey=`${top(nav).id}` width="100%" height="100%"
      outlet

component Home
  view
    column
      link href="/notes/42" window="reuse" testId="lnk-reuse"
        text "Reuse"
      link href="/notes/42" window="auto" testId="lnk-auto"
        text "Auto"
      link href="/notes/42" window="new" testId="lnk-new"
        text "New"
      link href="https://example.com/docs" target="_blank" testId="lnk-blank"
        text "Blank"

component Note
  props
    id: number
  view
    text `Note ${id}`

component NotFound
  props
    url: string
  view
    text url
"#;
    let plan = contract::compile(src).expect("link window app compiles");
    let app = ExactApp::new(plan);
    let mut engine = CoreEngine::new(app.plan(), 1, host(800.0)).expect("engine");
    engine.attach_app(app.clone(), true, || {});
    assert_eq!(engine.open("/").unwrap(), "/");
    let rev = take_and_ack(&mut engine);
    let mut live = exact_scene::Snapshot::default();
    apply_entries(&mut live, &rev);

    let send_nav =
        |engine: &mut CoreEngine, _live: &exact_scene::Snapshot, test_id: &str, _url: &str| {
            let node_id = find_node(engine, test_id);
            assert_eq!(engine.post(Event::Press { node: node_id }), Verdict::Queued);
            assert_eq!(engine.run(), Verdict::Accepted);
            engine.take_window_intents()
        };

    let reuse = send_nav(&mut engine, &live, "lnk-reuse", "/notes/42");
    assert_eq!(reuse.len(), 1);
    assert!(matches!(
        &reuse[0],
        WindowIntent::Open {
            url,
            target_id: Some(k),
            reuse: true,
            ..
        } if url == "/notes/42" && k.contains("/notes/42")
    ));

    let auto = send_nav(&mut engine, &live, "lnk-auto", "/notes/42");
    assert_eq!(auto.len(), 1);
    assert!(matches!(
        &auto[0],
        WindowIntent::Open {
            url,
            target_id: Some(_),
            reuse: true,
            ..
        } if url == "/notes/42"
    ));

    let fresh = send_nav(&mut engine, &live, "lnk-new", "/notes/42");
    assert_eq!(fresh.len(), 1);
    assert!(matches!(
        &fresh[0],
        WindowIntent::Open {
            url,
            target_id: None,
            reuse: false,
            ..
        } if url == "/notes/42"
    ));

    let blank = send_nav(&mut engine, &live, "lnk-blank", "https://example.com/docs");
    assert_eq!(blank.len(), 1);
    assert!(matches!(
        &blank[0],
        WindowIntent::Open {
            url,
            target_id: None,
            reuse: false,
            ..
        } if url == "https://example.com/docs"
    ));
}

#[test]
fn per_column_layout_foldable_hinge_native_placeholder_and_rooted_launch_1212_003() {
    let plan = contract::compile(SPLIT_AND_WINDOW_APP).expect("compiles");
    let app = ExactApp::new(Plan::decode(&plan.encode()).expect("decodes"));

    // 1. Open split at depth 1 on 1024px viewport: column 0 lays out at authored 240px (NOT 1024px)
    // and active `empty=NoFolder` placeholder lays out at 784px in column 1 on the VERY FIRST
    // boot layout pass (zero second layout turn, P1).
    let mut engine = CoreEngine::new(app.plan(), 10, host(1024.0)).expect("engine");
    engine.attach_app(app.clone(), true, || {});
    engine.open("/").expect("open split root");
    let boot_pass = engine.viewport_layout_pass();
    assert_eq!(
        boot_pass, 1,
        "column constraints must apply before first layout.flush() (P1)"
    );

    let mut live = exact_scene::Snapshot::default();
    let rev = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev);
    let entries = sorted_entries(&live);
    assert_eq!(
        entries.len(),
        2,
        "root visit + active empty=NoFolder placeholder"
    );
    let col0 = entries.iter().find(|e| e.column == 0).expect("col 0");
    let ph = entries
        .iter()
        .find(|e| e.column == 1)
        .expect("placeholder col 1");
    assert_eq!(col0.visit & exact_route::PLACEHOLDER_VISIT_BIT, 0);
    assert_ne!(ph.visit & exact_route::PLACEHOLDER_VISIT_BIT, 0);
    assert_ne!(col0.node, 0);
    assert_ne!(ph.node, 0);
    assert_eq!(col0.outlet, ph.outlet);

    let col0_box = live.item(col0.node).expect("col0 item").node;
    let ph_box = live.item(ph.node).expect("placeholder item").node;
    assert_eq!(col0_box.x, 0.0, "column-local origin x=0");
    assert_eq!(
        col0_box.width, 240.0,
        "col 0 constrained to authored 240px pre-flush"
    );
    assert_eq!(ph_box.x, 0.0, "placeholder column-local origin x=0");
    assert_eq!(
        ph_box.width, 784.0,
        "placeholder constrained to remaining 1024-240=784px"
    );

    // 2. Collapse viewport to 390px (< 600): single layout turn restores col 0 to 390px and
    // hides empty=NoFolder (no placeholder entry, zero width).
    let before_collapse = engine.viewport_layout_pass();
    assert_eq!(engine.resize(host(390.0).viewport), Verdict::Accepted);
    assert_eq!(engine.viewport_layout_pass(), before_collapse + 1);
    let rev_compact = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_compact);
    let compact_entries = sorted_entries(&live);
    assert_eq!(
        compact_entries.len(),
        1,
        "collapsed split emits no placeholder entry"
    );
    assert_eq!(compact_entries[0].column, 0);
    let compact_box = live
        .item(compact_entries[0].node)
        .expect("col0 compact")
        .node;
    assert_eq!(
        compact_box.width, 390.0,
        "collapsed col 0 restores full 390px viewport width"
    );

    // 3. Foldable hinge at 832px with hinge=[400, 432): col 0 lays out at 400px, col 1 at 400px,
    // zero overlap with [400, 432); degenerate (true, 0, 0) normalizes to hinge=None (authored 240px).
    assert_eq!(engine.resize(host(832.0).viewport), Verdict::Accepted);
    let rev_832 = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_832);
    engine.set_fold_geometry(true, 400, 32);
    let rects = engine.column_rects();
    assert_eq!(rects.len(), 2);
    assert_eq!((rects[0].x_px, rects[0].width_px), (0, 400));
    assert_eq!((rects[1].x_px, rects[1].width_px), (432, 400));
    let rev_fold = take_and_ack(&mut engine);
    apply_entries(&mut live, &rev_fold);
    let fold_entries = sorted_entries(&live);
    let fold_col0 = fold_entries
        .iter()
        .find(|e| e.column == 0)
        .expect("fold col0");
    let fold_ph = fold_entries
        .iter()
        .find(|e| e.column == 1)
        .expect("fold placeholder");
    assert_eq!(live.item(fold_col0.node).unwrap().node.width, 400.0);
    assert_eq!(live.item(fold_ph.node).unwrap().node.width, 400.0);

    // Degenerate (true, 0, 0) normalizes to hinge=None (authored width 240px, never width 0).
    engine.set_fold_geometry(true, 0, 0);
    let norm_rects = engine.column_rects();
    assert_eq!((norm_rects[0].x_px, norm_rects[0].width_px), (0, 240));
    assert_eq!((norm_rects[1].x_px, norm_rects[1].width_px), (240, 592));

    // 4. Secondary window booted with `open_rooted` retains ONLY the target route (no ancestors).
    let mut secondary = CoreEngine::new(app.plan(), 11, host(1024.0)).expect("secondary");
    secondary.attach_app(app.clone(), false, || {});
    let url = secondary
        .open_rooted("/folders/1/notes/2")
        .expect("open_rooted secondary");
    assert_eq!(url, "/folders/1/notes/2");
    let mut sec_live = exact_scene::Snapshot::default();
    let rev_sec = take_and_ack(&mut secondary);
    apply_entries(&mut sec_live, &rev_sec);
    let sec_entries = sorted_entries(&sec_live);
    assert_eq!(
        sec_entries.len(),
        1,
        "rooted secondary window must not retain ancestor folders/folder visits"
    );
    assert_eq!(sec_entries[0].column, 0);

    // 5. Concurrent `broadcast_fence` vs `unregister_window` with RAII drop guard:
    // drop runs *exactly once*, strictly after any in-flight `WindowWaker::wake()` finishes.
    struct Guard(Arc<AtomicUsize>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drop_count = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(std::sync::Barrier::new(2));
    let release = Arc::new(std::sync::Barrier::new(2));
    let entered_cb = entered.clone();
    let release_cb = release.clone();
    let guard = Guard(drop_count.clone());
    app.register_window(
        99,
        Some("exact:entity:note:/folders/1/notes/99".into()),
        move || {
            let _keep = &guard;
            entered_cb.wait();
            release_cb.wait();
        },
    );
    assert_eq!(
        app.find_window_by_target("exact:entity:note:/folders/1/notes/99"),
        Some(99)
    );
    let app_b = app.clone();
    let broadcaster = std::thread::spawn(move || {
        app_b.broadcast_fence(10, "/".into());
    });
    entered.wait();
    // Unregister while `broadcast_fence` holds a cloned `Arc<WindowWaker>` mid-callback!
    app.unregister_window(99);
    assert_eq!(
        drop_count.load(Ordering::SeqCst),
        0,
        "RAII wake guard must not drop while broadcast_fence holds an in-flight Arc clone"
    );
    assert_eq!(
        app.find_window_by_target("exact:entity:note:/folders/1/notes/99"),
        None
    );
    release.wait();
    broadcaster.join().expect("broadcaster joins cleanly");
    assert_eq!(
        drop_count.load(Ordering::SeqCst),
        1,
        "RAII wake guard must drop exactly once after in-flight broadcast completes"
    );
}

#[test]
fn split_column_layout_preserves_authored_styles_and_pops_window_intents_fifo() {
    let app_src = r##"
routes nav
  inbox "/" split Inbox width=320 minWidth=600 empty=NoMessage
    thread "/inbox/:id: uint" Thread
  viewer "/viewer/:id: uint" Viewer window=reuse
    when signedIn else redirect signedOut
  scratch "/scratch" Scratch window=new
  signedOut "/signed-out" SignedOut
  notfound NotFound

component App
  state signedIn = true
  action openBoth
    openWindow("/viewer/1")
    openWindow("/scratch")
  action signOut
    signedIn = false
    nav = reset(nav, "/signed-out")
  provide
    openBoth = openBoth
    signOut = signOut
  view
    main width="100%" height="100%" background-color="#ffffff"
      outlet

component Inbox
  inject
    openBoth: action
    signOut: action
  action open1
    nav = push(nav, "/inbox/1")
  view
    column position="absolute" inset=0 padding=20 background-color="#f1f5f9"
      text "Inbox"
      button press=open1 testId="open-1"
        text "Message 1"
      button press=openBoth testId="open-both"
        text "Open Two Windows"
      button press=signOut testId="sign-out"
        text "Sign Out"

component NoMessage
  view
    column position="absolute" inset=0 padding=40 background-color="#ffffff"
      text "Select a Message"

component Thread
  props
    id: number
  view
    column position="absolute" inset=0 padding=32 background-color="#eff6ff"
      text `Thread ${id}`
      link href=path("viewer", id) target="_blank" testId="blank-link"
        text "Open in Window"

component Viewer
  props
    id: number
  view
    column position="absolute" inset=0 padding=32 background-color="#fef3c7"
      text `Viewer ${id}`

component Scratch
  view
    column position="absolute" inset=0 padding=32 background-color="#dcfce7"
      text "Scratch"

component SignedOut
  view
    column position="absolute" inset=0 padding=40 background-color="#fee2e2"
      text "Signed Out"

component NotFound
  props
    url: string
  view
    column position="absolute" inset=0 padding=32
      text url
"##;
    let plan = contract::compile(app_src).expect("compiles");
    // Static Core linking accepts `<link href=path("viewer", id)>` without `style-binding.computed`.
    let decoded = Plan::decode(&plan.encode()).expect("decodes");
    let app = ExactApp::new(decoded);
    let mut eng = CoreEngine::new(app.plan(), 1, host(1032.0)).expect("engine");
    eng.attach_app(app.clone(), true, || {});
    eng.open("/").expect("open");
    let rev = take_and_ack(&mut eng);
    let mut nodes = std::collections::BTreeMap::new();
    for n in &rev.nodes {
        nodes.insert(n.node, (n.x, n.y, n.width, n.height));
    }
    let sidebar = rev
        .entries
        .iter()
        .find(|e| e.column == 0)
        .expect("sidebar entry");
    let placeholder = rev
        .entries
        .iter()
        .find(|e| e.visit & exact_route::PLACEHOLDER_VISIT_BIT != 0)
        .expect("placeholder entry");
    assert_eq!(nodes[&sidebar.node], (0.0, 0.0, 320.0, 800.0));
    assert_eq!(nodes[&placeholder.node], (0.0, 0.0, 712.0, 800.0));

    // Push Thread #1 into column 1: exact 712pt width at (0, 0), no vertical stacking.
    let open1 = find_node(&mut eng, "open-1");
    assert_eq!(eng.post(Event::Press { node: open1 }), Verdict::Queued);
    assert_eq!(eng.run(), Verdict::Accepted);
    let rev_thread = take_and_ack(&mut eng);
    for n in &rev_thread.nodes {
        nodes.insert(n.node, (n.x, n.y, n.width, n.height));
    }
    let detail = rev_thread
        .entries
        .iter()
        .find(|e| e.column == 1 && e.visit & exact_route::PLACEHOLDER_VISIT_BIT == 0)
        .expect("thread entry");
    assert_eq!(nodes[&detail.node], (0.0, 0.0, 712.0, 800.0));

    // Pop two queued window intents in FIFO order.
    let open_both = find_node(&mut eng, "open-both");
    assert_eq!(eng.post(Event::Press { node: open_both }), Verdict::Queued);
    assert_eq!(eng.run(), Verdict::Accepted);
    let first = eng.pop_window_intent().expect("first window intent");
    let second = eng.pop_window_intent().expect("second window intent");
    assert!(eng.pop_window_intent().is_none());
    match first {
        exact_engine_api::WindowIntent::Open { url, reuse, .. } => {
            assert_eq!(url, "/viewer/1");
            assert!(reuse);
        }
        other => panic!("expected reuse Open first, got {other:?}"),
    }
    match second {
        exact_engine_api::WindowIntent::Open { url, reuse, .. } => {
            assert_eq!(url, "/scratch");
            assert!(!reuse);
        }
        other => panic!("expected new Open second, got {other:?}"),
    }

    // Reset to non-split SignedOut: authored `position="absolute" inset=0` stays intact on
    // SignedOut AND is restored on Inbox (full 1032x800 at y=0, never vertically stacked).
    let sign_out = find_node(&mut eng, "sign-out");
    assert_eq!(eng.post(Event::Press { node: sign_out }), Verdict::Queued);
    assert_eq!(eng.run(), Verdict::Accepted);
    let rev_out = take_and_ack(&mut eng);
    for n in &rev_out.nodes {
        nodes.insert(n.node, (n.x, n.y, n.width, n.height));
    }
    let signed_out_entry = rev_out.entries.iter().last().expect("signed out entry");
    assert_eq!(nodes[&signed_out_entry.node], (0.0, 0.0, 1032.0, 800.0));

    // Rooted secondary window (Viewer #1) never loses its authored `position="absolute" inset=0`.
    let mut win2 = CoreEngine::new(app.plan(), 2, host(1032.0)).expect("win2");
    win2.attach_app(app.clone(), false, || {});
    win2.open_rooted("/viewer/1").expect("open_rooted");
    let rev_v = take_and_ack(&mut win2);
    let viewer_entry = rev_v.entries.first().expect("viewer entry");
    let viewer_node = rev_v
        .nodes
        .iter()
        .find(|n| n.node == viewer_entry.node)
        .expect("viewer node");
    assert_eq!(
        (
            viewer_node.x,
            viewer_node.y,
            viewer_node.width,
            viewer_node.height
        ),
        (0.0, 0.0, 1032.0, 800.0)
    );
}
