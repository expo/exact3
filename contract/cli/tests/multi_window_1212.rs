//! End-to-end compiler & Plan IR verification for `LLP 1212.000` adaptive `split` routes,
//! `window=` targeting policies, `empty=` placeholders, and `openWindow(...)` commands.

#[test]
fn adaptive_split_and_window_policies_compile_and_round_trip_plan_wire() {
    let src = r#"
routes nav
  folders "/" split FoldersList width=240 minWidth=600 empty=NoFolder
    folder "/folders/:fid: uint" split NotesList width=300 minWidth=960 empty=NoNote
      note "/folders/:fid: uint/notes/:id: uint" NoteDetail window=reuse
    compose "/compose" modal Compose window=new
  settings "/settings" Settings window=single
  notfound NotFound

component App
  action openDetail(fid: number, id: number)
    nav = open(nav, path("note", fid, id))
  action popOut(fid: number, id: number)
    openWindow(path("note", fid, id))
  action popOutFresh(fid: number, id: number)
    openWindow(path("note", fid, id), reuse=false)
  view
    main navigationKey=`${top(nav).id}`
      outlet

component FoldersList
  view
    text "Folders"

component NotesList
  props
    fid: number
  view
    text `Folder ${fid}`

component NoteDetail
  props
    fid: number
    id: number
  view
    text `Note ${fid}/${id}`

component Compose
  view
    text "Compose"

component Settings
  view
    text "Settings"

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
    let plan = contract::compile(src).expect("3-pane split + openWindow compiles cleanly");
    let bytes = plan.encode();
    let decoded = exact_plan::Plan::decode(&bytes).expect("plan wire round-trip succeeds");

    assert_eq!(decoded.route_splits.len(), 2);
    assert_eq!(
        decoded.str(decoded.routes[decoded.route_splits[0].route.0 as usize].name),
        "folders"
    );
    assert_eq!(
        (
            decoded.route_splits[0].width,
            decoded.route_splits[0].min_width
        ),
        (240, 600)
    );
    assert_eq!(
        decoded.str(decoded.routes[decoded.route_splits[1].route.0 as usize].name),
        "folder"
    );
    assert_eq!(
        (
            decoded.route_splits[1].width,
            decoded.route_splits[1].min_width
        ),
        (300, 960)
    );

    assert_eq!(decoded.route_windows.len(), 3);
    let win_policy = |name: &str| {
        decoded
            .route_windows
            .iter()
            .find(|w| decoded.str(decoded.routes[w.route.0 as usize].name) == name)
            .map(|w| w.policy)
    };
    assert_eq!(win_policy("note"), Some(1)); // reuse
    assert_eq!(win_policy("settings"), Some(2)); // single
    assert_eq!(win_policy("compose"), Some(3)); // new
    assert_eq!(win_policy("folders"), None); // current omitted (P9)
}

#[test]
fn non_split_single_window_plan_emits_zero_split_and_window_rows() {
    let src = r#"
routes nav
  home "/" Home
    item "/items/:id" Item
  notfound NotFound

component App
  view
    main navigationKey=`${top(nav).id}`
      outlet

component Home
  view
    text "Home"

component Item
  props
    id: string
  view
    text id

component NotFound
  props
    url: string
  view
    text url
"#;
    let plan = contract::compile(src).expect("plain routed app compiles");
    assert!(plan.route_splits.is_empty());
    assert!(plan.route_windows.is_empty());
}

#[test]
fn compile_time_refusals_catch_invalid_splits_empty_components_window_policies_and_open_window() {
    let cases: &[(&str, &str)] = &[
        (
            "route-split-leaf",
            r#"
routes nav
  home "/" split Home
component App
  view
    outlet
component Home
  view
    text "Home"
"#,
        ),
        (
            "route-split-modal",
            r#"
routes nav
  home "/" Home
    sheet "/s" split modal Sheet
      child "/s/c" Child
component App
  view
    outlet
component Home
  view
    text "Home"
component Sheet
  view
    text "Sheet"
component Child
  view
    text "Child"
"#,
        ),
        (
            "route-split-depth",
            r#"
routes nav
  a "/" split A
    b "/b" split B
      c "/b/c" split C
        d "/b/c/d" D
component App
  view
    outlet
component A
  view
    text "A"
component B
  view
    text "B"
component C
  view
    text "C"
component D
  view
    text "D"
"#,
        ),
        (
            "route-split-field",
            r#"
routes nav
  home "/" Home width=320
component App
  view
    outlet
component Home
  view
    text "Home"
"#,
        ),
        (
            "route-split-width",
            r#"
routes nav
  home "/" split Home width=600 minWidth=500
    child "/c" Child
component App
  view
    outlet
component Home
  view
    text "Home"
component Child
  view
    text "Child"
"#,
        ),
        (
            "route-split-empty",
            r#"
type S = {
  x: string,
}
source s() -> S:
  url "https://example.com/s"
routes nav:
  home "/" split Home empty=ImpureEmpty:
    child "/c" Child
component App:
  view:
    outlet
component Home:
  view:
    text "Home"
component Child:
  view:
    text "Child"
component ImpureEmpty:
  resource r = s() as shape S else empty()
  view:
    text r.x
"#,
        ),
        (
            "route-window-policy",
            r#"
routes nav
  home "/" Home window=invalid
component App
  view
    outlet
component Home
  view
    text "Home"
"#,
        ),
        (
            "route-template",
            r#"
routes nav
  home "/" Home
    note "/notes/:id" Note
component App
  action bad(id: string)
    openWindow(`/notes/${id}`)
  view
    outlet
component Home
  view
    text "Home"
component Note
  props
    id: string
  view
    text id
"#,
        ),
        (
            "type-open-window",
            r#"
routes nav
  home "/" Home
component App
  action bad
    openWindow(path("home"), reuse="yes")
  view
    outlet
component Home
  view
    text "Home"
"#,
        ),
    ];

    for (expected_id, src) in cases {
        let err = contract::compile(src).expect_err(&format!("expected refusal {expected_id}"));
        let text = format!("{err:?}");
        assert!(
            text.contains(expected_id),
            "expected error `{expected_id}`, got: {text}"
        );
    }
}

#[test]
fn settled_guard_compile_time_soundness_and_plan_wire_round_trip_1212_001() {
    // Valid settled resource-backed guard with ancestor propagation and pure `pending=`:
    let ok_src = r#"
type Session = {
  signedIn: bool,
}

source getSession() -> Session:
  url "https://notes.example/session"

routes nav pending=AuthSplash:
  home "/" Home:
    secret "/secret" Secret:
      when canEnter else redirect login
      child "/secret/child" Child
  login "/login" Login
  notfound NotFound

component App:
  resource session = getSession() as shape Session else empty()
  derive canEnter = session.signedIn
  view:
    main navigationKey=`${top(nav).id}`:
      outlet

component AuthSplash:
  view:
    text "Checking session..."

component Home:
  view:
    text "Home"

component Secret:
  view:
    text "Secret"

component Child:
  view:
    text "Child"

component Login:
  view:
    text "Login"

component NotFound:
  props:
    url: string
  view:
    text url
"#;
    let plan = contract::compile(ok_src).expect("settled guard app compiles");
    let decoded = exact_plan::Plan::decode(&plan.encode()).expect("plan decodes");
    // Ancestor guard on `secret` is propagated onto `child` (2 rows total).
    assert_eq!(decoded.route_guards.len(), 2);
    assert!(decoded.route_hold_slot().is_some());
    for g in &decoded.route_guards {
        assert_eq!(decoded.route_guard_resources(g), vec![0]);
        assert_eq!(decoded.str(g.pending_component), "AuthSplash");
        assert_eq!(g.hold_slot, decoded.route_hold_slot());
    }

    // W1 compile-time refusals (`LLP 1212.001` D1/D2):
    let bad_cases: &[(&str, &str)] = &[
        (
            "type-route-guard-bool",
            r#"
routes nav
  home "/" Home
    secret "/secret" Secret
      when count else redirect login
  login "/login" Login
component App
  state count = 1
  view
    outlet
component Home
  view
    text "Home"
component Secret
  view
    text "Secret"
component Login
  view
    text "Login"
"#,
        ),
        (
            "type-route-guard-scope",
            r#"
routes nav
  home "/" Home
    secret "/secret/:id" Secret
      when id == "1" else redirect login
  login "/login" Login
component App
  view
    outlet
component Home
  view
    text "Home"
component Secret
  props
    id: string
  view
    text id
component Login
  view
    text "Login"
"#,
        ),
        (
            "route-guard-target-params",
            r#"
routes nav
  home "/" Home
    secret "/secret" Secret
      when ok else redirect errPage
  errPage "/err/:code" ErrPage
component App
  state ok = false
  view
    outlet
component Home
  view
    text "Home"
component Secret
  view
    text "Secret"
component ErrPage
  props
    code: string
  view
    text code
"#,
        ),
        (
            "route-guard-cycle",
            r#"
routes nav
  home "/" Home
    parent "/p" Parent
      when ok else redirect nested
      nested "/p/nested" Nested
component App
  state ok = false
  view
    outlet
component Home
  view
    text "Home"
component Parent
  view
    text "P"
component Nested
  view
    text "N"
"#,
        ),
        (
            "route-guard-static-render",
            r#"
routes nav
  home "/" Home
    secret "/secret" Secret render=build
      when ok else redirect login
  login "/login" Login
component App
  state ok = true
  view
    outlet
component Home
  view
    text "Home"
component Secret
  view
    text "Secret"
component Login
  view
    text "Login"
"#,
        ),
        (
            "route-guard-resource-shape",
            r#"
type Session = {
  signedIn: bool,
}
source getSession(org: string) -> Session:
  url "https://notes.example/session"
routes nav:
  home "/" Home:
    secret "/secret" Secret:
      when session.signedIn else redirect login
  login "/login" Login
component App:
  state org = "a"
  resource session = getSession(org) as shape Session else empty()
  view:
    outlet
component Home:
  view:
    text "Home"
component Secret:
  view:
    text "Secret"
component Login:
  view:
    text "Login"
"#,
        ),
        (
            "route-guard-pending-pure",
            r#"
routes nav pending=BadPending
  home "/" Home
component App
  view
    outlet
component Home
  view
    text "Home"
component BadPending
  props
    label: string
  view
    text label
"#,
        ),
    ];

    for (expected_id, src) in bad_cases {
        let err = contract::compile(src).expect_err(&format!("expected refusal {expected_id}"));
        let text = format!("{err:?}");
        assert!(
            text.contains(expected_id),
            "expected error `{expected_id}`, got: {text}"
        );
    }
}

#[test]
fn multiline_route_clauses_detents_and_resizable_split_bounds_1212_002() {
    let ok_src = r#"
routes nav
  folders "/" split FoldersList
    width=240
    minWidth=600
    minPane=180
    maxPane=420
    empty=NoFolder
    folder "/folders/:fid: uint" split NotesList
      ?edit: bool = false
      width=300
      minWidth=960
      minPane=220
      maxPane=480
      empty=NoNote
      note "/folders/:fid: uint/notes/:id: uint" NoteDetail
        ?tab: string = "body"
        when ready else redirect folders
        window=reuse
    compose "/compose" modal Compose
      detents="medium large"
      window=new
  notfound NotFound

component App
  state ready = true
  view
    main navigationKey=`${top(nav).id}`
      outlet

component FoldersList
  view
    text "Folders"

component NotesList
  props
    fid: number
    edit: bool
  view
    text `Folder ${fid}`

component NoteDetail
  props
    fid: number
    id: number
    tab: string
  view
    text `Note ${fid}/${id}/${tab}`

component Compose
  view
    text "Compose"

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
    let plan =
        contract::compile(ok_src).expect("multiline route clauses + minPane/maxPane compile");
    let decoded = exact_plan::Plan::decode(&plan.encode()).expect("plan wire round-trip");
    assert_eq!(decoded.route_splits.len(), 2);
    assert_eq!(
        (
            decoded.route_splits[0].width,
            decoded.route_splits[0].min_width,
            decoded.route_splits[0].min_pane,
            decoded.route_splits[0].max_pane
        ),
        (240, 600, 180, 420)
    );
    assert_eq!(
        (
            decoded.route_splits[1].width,
            decoded.route_splits[1].min_width,
            decoded.route_splits[1].min_pane,
            decoded.route_splits[1].max_pane
        ),
        (300, 960, 220, 480)
    );

    let bad_cases: &[(&str, &str)] = &[
        (
            "syntax-route-clause-order",
            r#"
routes nav
  folders "/" split FoldersList
    note "/notes/:id" Note
    width=240
component App
  view
    outlet
component FoldersList
  view
    text "Folders"
component Note
  props
    id: string
  view
    text id
"#,
        ),
        (
            "syntax-route-clause-order",
            r#"
routes nav
  folders "/" FoldersList
    note "/notes/:id" Note
    ?edit: bool = false
component App
  view
    outlet
component FoldersList
  view
    text "Folders"
component Note
  props
    id: string
  view
    text id
"#,
        ),
        (
            "syntax-route-presentation",
            r#"
routes nav
  home "/" Home
    sheet "/s" modal fullscreen Sheet
component App
  view
    outlet
component Home
  view
    text "Home"
component Sheet
  view
    text "Sheet"
"#,
        ),
        (
            "route-detents",
            r#"
routes nav
  home "/" Home detents="medium"
component App
  view
    outlet
component Home
  view
    text "Home"
"#,
        ),
        (
            "route-detents",
            r#"
routes nav
  home "/" Home
    sheet "/s" modal Sheet detents="bogus"
component App
  view
    outlet
component Home
  view
    text "Home"
component Sheet
  view
    text "Sheet"
"#,
        ),
        (
            "route-split-field",
            r#"
routes nav
  home "/" split Home minPane=180
    child "/c" Child
component App
  view
    outlet
component Home
  view
    text "Home"
component Child
  view
    text "Child"
"#,
        ),
        (
            "route-split-width",
            r#"
routes nav
  home "/" split Home width=240 minPane=300 maxPane=250
    child "/c" Child
component App
  view
    outlet
component Home
  view
    text "Home"
component Child
  view
    text "Child"
"#,
        ),
        (
            "route-split-width",
            r#"
routes nav
  home "/" split Home width=160 minPane=180 maxPane=400
    child "/c" Child
component App
  view
    outlet
component Home
  view
    text "Home"
component Child
  view
    text "Child"
"#,
        ),
        (
            "route-split-width",
            r#"
routes nav
  folders "/" split Folders width=240 minWidth=600 minPane=200 maxPane=400
    folder "/f/:id" split Folder width=300 minWidth=450 minPane=250 maxPane=400
      note "/f/:id/n/:nid" Note
component App
  view
    outlet
component Folders
  view
    text "Folders"
component Folder
  props
    id: string
  view
    text id
component Note
  props
    id: string
    nid: string
  view
    text nid
"#,
        ),
    ];

    for (expected_id, src) in bad_cases {
        let err = contract::compile(src).expect_err(&format!("expected refusal {expected_id}"));
        let text = format!("{err:?}");
        assert!(
            text.contains(expected_id),
            "expected error `{expected_id}`, got: {text}"
        );
    }
}

#[test]
fn link_href_validation_link_window_lowering_and_open_window_activation_warning_1212_002() {
    // Valid: routes, static redirect, external URL template, fragment template, and `link window=`.
    let ok_src = r#"
routes nav
  home "/" Home
    note "/notes/:id: uint" Note window=reuse
  redirect "/old" -> home status=301
  notfound NotFound

component App
  state id = 7
  state draft = "sec"
  view
    main navigationKey=`${top(nav).id}`
      outlet

component Home
  state id = 7
  state draft = "sec"
  view
    column
      link href="/notes/7" window="reuse"
        text "Reuse Note"
      link href="/notes/7" window="auto"
        text "Auto Note"
      link href="/notes/7" window="new"
        text "New Note"
      link href="/old"
        text "Old Redirect"
      link href=`https://example.com/${id}` target="_blank"
        text "External"
      link href=`/notes/7#${draft}`
        text "Fragment"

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
    let plan = contract::compile(ok_src).expect("valid links and link window= compile cleanly");
    let targets: Vec<&str> = plan
        .bindings
        .iter()
        .filter(|b| {
            b.kind == exact_plan::BindingKind::Prop && b.id == exact_kernel_style::PropId::Target as u16
        })
        .filter_map(|b| {
            let mut ops = exact_plan::bytecode::instructions(plan.code(b.expr));
            let first = ops.next()?.ok()?;
            (first.op == exact_plan::Opcode::Str)
                .then(|| plan.str(exact_plan::StrId(first.args[0] as u32)))
        })
        .collect();
    assert!(targets.contains(&"_exact_reuse"), "got {targets:?}");
    assert!(targets.contains(&"_exact_auto"), "got {targets:?}");
    assert!(targets.contains(&"_exact_new"), "got {targets:?}");
    assert!(targets.contains(&"_blank"), "got {targets:?}");

    // Refusals (W1):
    let bad_cases: &[(&str, &str)] = &[
        (
            "type-link-href",
            r#"
routes nav
  home "/" Home
component App
  view
    link href="/missing"
      text "Bad"
component Home
  view
    text "Home"
"#,
        ),
        (
            "route-template",
            r#"
routes nav
  home "/" Home
    note "/notes/:id" Note
component App
  state id = "7"
  view
    link href=`/notes/${id}`
      text "Bad template"
component Home
  view
    text "Home"
component Note
  props
    id: string
  view
    text id
"#,
        ),
        (
            "type-link-window",
            r#"
routes nav
  home "/" Home
component App
  view
    link href="/" target="_blank" window="reuse"
      text "Conflict"
component Home
  view
    text "Home"
"#,
        ),
        (
            "lower-attr-value",
            r#"
routes nav
  home "/" Home
component App
  view
    link href="/" target="_exact_reuse"
      text "Reserved target"
component Home
  view
    text "Home"
"#,
        ),
    ];
    for (expected_id, src) in bad_cases {
        let err = contract::compile(src).expect_err(&format!("expected refusal {expected_id}"));
        let text = format!("{err:?}");
        assert!(
            text.contains(expected_id),
            "expected error `{expected_id}`, got: {text}"
        );
    }

    // Warning (W1): `openWindow` inside a timer task emits `warn-open-window-activation`.
    let timer_src = r#"
routes nav
  home "/" Home
  other "/other" Other

component App
  task pop mount
    after(500, doPop)
  action doPop
    openWindow(path("other"))
  view
    outlet

component Home
  view
    text "Home"

component Other
  view
    text "Other"
"#;
    let parsed = contract_syntax::parse(timer_src).expect("parse timer app");
    let checked = contract_types::check(&parsed, |_| false).expect("typecheck timer app");
    let warnings = contract_lower::warnings(&checked);
    assert!(
        warnings
            .iter()
            .any(|w| w.id == "warn-open-window-activation"),
        "expected warn-open-window-activation, got: {warnings:?}"
    );
}
