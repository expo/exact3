//! End-to-end compiler & Plan IR verification for declarative typed routing (`LLP 1209` D2).

use exact_plan::{RouteParamKind, RoutePresentation};

#[test]
fn declarative_typed_routes_compile_params_queries_redirects_guards_modals_shell_and_reset() {
    let src = r#"
enum SortOrder = Relevance | Newest

routes nav shell=AppShell:
  notes "/" NotesList:
    newNote "/notes/new" modal NewNote detents="medium,large"
    preview "/notes/preview" fullscreen PreviewNote
    inspector "/notes/inspect" modal-on-compact InspectorNote
    note "/notes/:id: uint" ?edit: bool = false & sort: SortOrder = Relevance NoteDetail:
      when signedIn else redirect login
  login "/login" ?next: string = "/" Login
  redirect "/n/:id: uint" -> note status = 301
  notfound NotFound

component App:
  state signedIn = true
  action openNote(n: number):
    nav = push(nav, path("note", n))
  action signOut:
    signedIn = false
    nav = reset(nav, "/login")
  view:
    column:
      outlet

component AppShell:
  slot
  view:
    column testId="shell":
      children

component NotesList:
  view:
    text "Notes"

component NoteDetail:
  props:
    id: number
    edit: bool
    sort: string
  state draft = ""
  view:
    column:
      text `${id}` testId="note-id"
      text `${edit}` testId="note-edit"
      text sort testId="note-sort"

component NewNote:
  view:
    text "New"

component PreviewNote:
  view:
    text "Preview"

component InspectorNote:
  view:
    text "Inspect"

component Login:
  props:
    next: string
  view:
    text next

component NotFound:
  view:
    text "404"
"#;

    let plan = contract::compile(src).expect("declarative typed routes compile cleanly");
    // Re-decode through binary codec to verify wire round-trip.
    let bytes = plan.encode();
    let decoded = exact_plan::Plan::decode(&bytes).expect("plan wire decode succeeds");

    // Presentations & detents on routes.
    let find_route = |name: &str| {
        decoded
            .routes
            .iter()
            .find(|r| decoded.str(r.name) == name)
            .unwrap()
    };
    assert_eq!(find_route("notes").presentation, RoutePresentation::Push);
    assert_eq!(find_route("newNote").presentation, RoutePresentation::Sheet);
    assert_eq!(decoded.str(find_route("newNote").detents), "medium,large");
    assert_eq!(
        find_route("preview").presentation,
        RoutePresentation::FullScreen
    );
    assert_eq!(
        find_route("inspector").presentation,
        RoutePresentation::ModalOnCompact
    );

    // Route-scoped typed path & query params.
    let id_param = decoded
        .route_params
        .iter()
        .find(|p| decoded.str(p.name) == "id")
        .expect("id path param emitted");
    assert!(!id_param.is_query);
    assert_eq!(id_param.kind, RouteParamKind::SafeUint);
    assert!(id_param.identity);

    let edit_param = decoded
        .route_params
        .iter()
        .find(|p| decoded.str(p.name) == "edit")
        .expect("edit query param emitted");
    assert!(edit_param.is_query);
    assert_eq!(edit_param.kind, RouteParamKind::Bool);
    assert_eq!(decoded.str(edit_param.default_value), "false");

    let sort_param = decoded
        .route_params
        .iter()
        .find(|p| decoded.str(p.name) == "sort")
        .expect("sort enum query param emitted");
    assert!(sort_param.is_query);
    assert_eq!(sort_param.kind, RouteParamKind::Enum);
    assert_eq!(decoded.str(sort_param.enum_values), "Relevance,Newest");

    // Static redirect rule emitted.
    assert_eq!(decoded.redirects.len(), 1);
    assert_eq!(decoded.str(decoded.redirects[0].from_pattern), "/n/:id");
    assert_eq!(decoded.redirects[0].status, 301);
    assert_eq!(decoded.str(decoded.redirects[0].param_map), "id=id");

    // Synchronous route guard emitted.
    assert_eq!(decoded.route_guards.len(), 1);
    assert_eq!(decoded.str(decoded.route_guards[0].slot_name), "signedIn");
    let guard_target = &decoded.routes[decoded.route_guards[0].redirect_to.0 as usize];
    assert_eq!(decoded.str(guard_target.name), "login");
}

#[test]
fn seeded_invalid_typed_path_arg_redirect_overlap_and_guard_target_are_refused() {
    // 1. Seeded: passing string to `:id: uint` in `path("note", ...)` is refused.
    let bad_path_arg = r#"
routes nav
  notes "/" NotesList
    note "/notes/:id: uint" NoteDetail
  notfound NotFound

component App
  action goBad
    nav = push(nav, path("note", "not-a-number"))
  view
    outlet

component NotesList
  view
    text "Notes"

component NoteDetail
  props
    id: number
  view
    text `${id}`

component NotFound
  view
    text "404"
"#;
    let err = contract::compile(bad_path_arg).unwrap_err().to_string();
    assert!(
        err.contains("number") || err.contains("uint") || err.contains("type"),
        "expected typed path arg mismatch, got: {err}"
    );

    // 2. Seeded: redirect overlapping an existing route pattern is refused (acyclic by construction).
    let overlap_redirect = r#"
routes nav
  notes "/" NotesList
    note "/notes/:id: uint" NoteDetail
  redirect "/notes/:id: uint" -> note
  notfound NotFound

component App
  view
    outlet

component NotesList
  view
    text "Notes"

component NoteDetail
  props
    id: number
  view
    text `${id}`

component NotFound
  view
    text "404"
"#;
    let err = contract::compile(overlap_redirect).unwrap_err().to_string();
    assert!(
        err.contains("redirect") || err.contains("overlap") || err.contains("shadow"),
        "expected redirect overlap error, got: {err}"
    );

    // 3. Seeded: guard targeting an undeclared route is refused.
    let bad_guard = r#"
routes nav
  notes "/" NotesList
    when signedIn else redirect nonexistent
  notfound NotFound

component App
  state signedIn = true
  view
    outlet

component NotesList
  view
    text "Notes"

component NotFound
  view
    text "404"
"#;
    let err = contract::compile(bad_guard).unwrap_err().to_string();
    assert!(
        err.contains("nonexistent") || err.contains("guard") || err.contains("route"),
        "expected undeclared guard target error, got: {err}"
    );
}
