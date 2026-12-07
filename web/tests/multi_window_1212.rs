//! End-to-end Web publication, P9 zero-cost, cross-tab auth-fence, foldable CSS,
//! `openWindow`, `<a target rel>`, and embedded history-mode checks for `LLP 1212.000`.

use exact_static_web::route_embed::{embed_adapter, shadow_css, HistoryMode};
use std::path::PathBuf;

fn build_site(name: &str, src: &str) -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    std::fs::copy(
        root.join("apps/hello/app.json"),
        dir.path().join("app.json"),
    )
    .expect("copy app.json");
    std::fs::write(dir.path().join("app.contract"), src).expect("write contract");
    let out = dir.path().join("dist");
    let env = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().to_path_buf(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(
        env.exit_code, 0,
        "build failed for {name}: {:?}",
        env.findings
    );
    let mut combined = String::new();
    for entry in std::fs::read_dir(&out).expect("read dist") {
        let path = entry.unwrap().path();
        if path.is_file() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                combined.push_str(&text);
                combined.push('\n');
            }
        }
    }
    (dir, combined)
}

#[test]
fn target_rel_attributes_and_open_window_with_opaque_hash_and_p9_zero_cost() {
    let with_window = r#"
routes nav
  notes "/" NotesList
    note "/notes/:id: uint" ?edit: bool = false & rev: string = "" identity NoteDetail window=reuse
  settings "/settings" Settings window=single
  notfound NotFound

component App
  action goNote
    nav = open(nav, path("note", 7))
  action popOut
    openWindow(path("note", 7))
  action popSettings
    openWindow(path("settings"))
  provide
    goNote = goNote
    popOut = popOut
    popSettings = popSettings
  view
    main navigationKey=`${top(nav).id}`
      outlet

component NotesList
  inject
    goNote: action
    popOut: action
    popSettings: action
  view
    column
      link href="/notes/7" target="_blank" rel="noopener noreferrer"
        text "Open Tab"
      button press=goNote
        text "Go Note"
      button press=popOut
        text "Pop Out"
      button press=popSettings
        text "Pop Settings"

component Settings
  view
    text "Settings"

component NoteDetail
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
    let (_d1, out1) = build_site("open-window-app", with_window);
    assert!(out1.contains("target=\"_blank\"") || out1.contains("target:'_blank'"));
    assert!(
        out1.contains("rel=\"noopener noreferrer\"") || out1.contains("rel:'noopener noreferrer'")
    );
    assert!(out1.contains("function routeOpenWindow("));
    assert!(out1.contains("function routeWinHash("));
    assert!(out1.contains("'exact_'+h.toString(16).padStart(16,'0')"));
    assert!(out1.contains("BroadcastChannel('exact:win:"));
    assert!(!out1.contains("BroadcastChannel('exact:win:'+scopeKey)"));
    assert!(!out1.contains("globalThis.navigation="));

    // P9: an ordinary routed app without `openWindow` or `split` or `guards`/`reset`
    // emits ZERO bytes for openWindow, split, foldable media, and cross-tab auth-fence.
    let plain_routed = r#"
routes nav
  home "/" Home
    item "/items/:id: uint" Item
  about "/about" About
  redirect "/old" -> home status=301
  notfound NotFound

component App
  state clicks = 0
  action goAbout
    clicks = clicks + 1
    nav = open(nav, "/about")
  provide
    goAbout = goAbout
    clicks = clicks
  view
    main navigationKey=`${top(nav).id}`
      outlet

component Home
  inject
    goAbout: action
    clicks: number
  view
    column
      text `Clicks ${clicks}`
      link href="/about"
        text "About"
      button press=goAbout
        text "Go About"

component Item
  props
    id: number
  view
    text `Item ${id}`

component About
  view
    text "About page"

component NotFound
  props
    url: string
  view
    text url
"#;
    let (_d2, out2) = build_site("plain-routed", plain_routed);
    assert!(!out2.contains("routeOpenWindow"));
    assert!(!out2.contains("routeWinHash"));
    assert!(!out2.contains("routeSplits"));
    assert!(!out2.contains("horizontal-viewport-segments"));
    assert!(!out2.contains("routeAfKey"));
    assert!(!out2.contains("globalThis.navigation="));
}

#[test]
fn declarative_split_emits_mobile_first_per_minwidth_foldable_rtl_and_empty_placeholder() {
    let split_app = r#"
routes nav
  folders "/" split Folders width=260 minWidth=600 empty=NoFolder
    notes "/folders/:fid: uint" split NotesList width=320 minWidth=960 empty=NoNote
      note "/folders/:fid: uint/notes/:id: uint" NoteDetail
      compose "/folders/:fid: uint/new" modal Compose
  notfound NotFound

component App
  action goNote
    nav = open(nav, path("note", 1, 2))
  provide
    goNote = goNote
  view
    main navigationKey=`${top(nav).id}`
      outlet

component Folders
  inject
    goNote: action
  view
    button press=goNote
      text "Open Note"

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

component NoFolder
  view
    text "Pick a folder"

component NoNote
  view
    text "Pick a note"

component NotFound
  props
    url: string
  view
    text url
"#;
    let (_d, out) = build_site("declarative-split", split_app);
    assert!(out.contains("@media (min-width:600px)"));
    assert!(out.contains("@media (min-width:960px)"));
    assert!(!out.contains("@media (width<"));
    assert!(out.contains("@media (horizontal-viewport-segments:2)"));
    assert!(out.contains("inset-inline:auto!important"));
    assert!(out.contains("env(viewport-segment-left 0 0)"));
    assert!(out.contains(":dir(rtl) [data-route-list][data-route-top=false]"));
    assert!(out.contains("[data-route-col=\"0\"][data-route-split-fold-hide]"));
    assert!(out.contains("data-route-split-empty"));
    assert!(out.contains("routeSplits="));
    assert!(out.contains("routeFoldMedia=matchMedia('(horizontal-viewport-segments:2)')"));
    assert!(out.contains("routeSplitDeclCommit"));
    assert!(out.contains(":not([data-route-list])"));
}

#[test]
fn cross_tab_auth_fence_emits_structured_storage_broadcast_and_clear_site_data_fail_closed() {
    let guarded = r#"
routes nav
  home "/" Home
    secret "/secret" Secret
      when signedIn else redirect login
  login "/login" Login
  notfound NotFound

component App
  state signedIn = true
  action signOut
    signedIn = false
    nav = reset(nav, "/login")
  provide
    signOut = signOut
  view
    main navigationKey=`${top(nav).id}`
      outlet

component Home
  inject
    signOut: action
  view
    button press=signOut
      text "Sign Out"

component Secret
  view
    text "Secret"

component Login
  view
    text "Login"

component NotFound
  props
    url: string
  view
    text url
"#;
    let (_d, out) = build_site("guarded-auth-fence", guarded);
    assert!(out.contains("routeAfKey='exact:af:"));
    assert!(!out.contains("routeAfKey='exact:af:'+scopeKey"));
    assert!(out.contains("routeFenceBump"));
    assert!(out.contains("routeFenceSync"));
    assert!(out.contains("e.key===null"));
    assert!(out.contains("visibilitychange"));
    assert!(out.contains("routeFencePoll()"));
    assert!(out.contains("typeof curRec.authGen!=='string'||curRec.authGen!==routeAuthGen"));

    // W1 (LLP 1212.001 D4): reset(...) without route guards emits zero auth-fence bytes.
    let unguarded_reset = r#"
routes nav
  home "/" Home
    item "/items/:id: uint" Item
  login "/login" Login
  redirect "/old" -> home status=301
  notfound NotFound

component App
  state count = 0
  action goHome
    count = count + 1
    nav = reset(nav, "/login")
  provide
    goHome = goHome
    count = count
  view
    main navigationKey=`${top(nav).id}`
      outlet

component Home
  inject
    goHome: action
    count: number
  view
    column
      text `Count ${count}`
      link href="/login"
        text "Login"
      button press=goHome
        text "Reset"

component Login
  view
    text "Login"

component Item
  props
    id: number
  view
    text `Item ${id}`

component NotFound
  props
    url: string
  view
    text url
"#;
    let (_d2, out2) = build_site("unguarded-reset", unguarded_reset);
    assert!(!out2.contains("routeAfKey"));
    assert!(!out2.contains("routeFenceBump"));
    assert!(!out2.contains("routeAuthGen"));
}

#[test]
fn embedded_memory_and_hash_history_adapters_and_shadow_css_isolate_host_page() {
    let mem = embed_adapter(HistoryMode::Memory, "/docs/1");
    assert!(mem.contains("routeEmbedAc=new AbortController()"));
    assert!(mem.contains("routeEmbedRoot=()=>r.getRootNode()"));
    assert!(mem.contains("r.exactDestroy="));
    assert!(!mem.contains("history.pushState"));
    assert!(!mem.contains("globalThis.navigation"));

    let hash = embed_adapter(HistoryMode::Hash, "/");
    assert!(hash.contains("hashchange"));
    assert!(hash.contains("routeEmbedAc.signal"));

    assert!(embed_adapter(HistoryMode::Document, "/").is_empty());

    let css = shadow_css(":root{color:red}@media (min-width:600px){.a{display:flex}}");
    assert!(css.contains(":host{container-type:inline-size;display:block}"));
    assert!(css.contains(":host{color:red}"));
    assert!(css.contains("@container (min-width:600px)"));
    assert!(!css.contains(":root"));
}
