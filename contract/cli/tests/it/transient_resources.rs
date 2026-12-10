//! `resource … transient` (LLP 1156.005 D4).

/// `transient` after a resource's shape reaches its plan row (LLP 1156.005 D4).
#[test]
fn a_transient_resource_is_marked_in_the_plan() {
    let src = include_str!("../../../corpus/surface.contract");
    let line = src
        .lines()
        .find(|l| l.trim_start().starts_with("resource "))
        .expect("a resource");
    let plan = contract::compile(src).unwrap();
    assert!(!plan.resources[0].transient);
    let marked = src.replace(line, &format!("{line} transient"));
    assert!(contract::compile(&marked).unwrap().resources[0].transient);
}

/// `keep` is for an exactSurface reader or a resource of a source declared in Contract
/// (LLP 1162.000 D2), never with `transient`; any other source is refused.
#[test]
fn keep_is_explicit_for_surface_readers_and_declared_sources_only() {
    let src = include_str!("../../../corpus/surface.contract");
    let line = src
        .lines()
        .find(|l| l.trim_start().starts_with("resource "))
        .unwrap();
    let marked = src.replace(line, &format!("{line} keep"));
    assert!(contract::compile(&marked).unwrap().resources[0].keep);
    let refused = contract::compile(&marked.replace("exactSurface", "exactCanvasPerformance"));
    assert_eq!(refused.unwrap_err().id, "lower-resource-keep");
    assert!(contract::compile(&src.replace(line, &format!("{line} transient keep"))).is_err());
    assert!(
        contract::compile(&contract_syntax::fmt::format(&marked).unwrap())
            .unwrap()
            .resources[0]
            .keep
    );
    let declared = DECLARED.replace("{args}", "\"/\"");
    assert!(contract::compile(&declared).unwrap().resources[1].keep);
}

const DECLARED: &str = "routes nav
  notes \"/\"
    note \"/notes/:id\"

type Note = {
  title: string,
}

source oneNote(id: string) as shape Note[]
  url \"https://notes.example/notes/{id}\"

component App
  state draft = \"\"
  derive open = top(nav).params.id
  resource first = oneNote(\"1\") as shape Note[] else empty()
  resource list = oneNote({args}) as shape Note[] else empty() keep
  view
    text \"Notes\"
";

/// A declared source's `keep` refuses, located at its resource, an identity the next launch
/// cannot know before an answer lands: another answer, a state that is not the router, or a
/// list's elements. Constants and the router, through derives, are admitted.
#[test]
fn a_declared_keep_reads_only_constants_and_the_router() {
    for args in ["\"1\"", "open", "top(nav).params.id"] {
        let src = DECLARED.replace("{args}", args);
        assert!(contract::compile(&src).unwrap().resources[1].keep, "{args}");
    }
    for (args, why) in [
        ("first.map((n) => n.title).join(\",\")", "another answer"),
        ("draft", "not the router"),
    ] {
        let error = contract::compile(&DECLARED.replace("{args}", args)).unwrap_err();
        assert_eq!(error.id, "lower-resource-keep-identity", "{args}");
        assert!(error.message.contains(why), "{args}: {}", error.message);
        assert_eq!(error.span.line, 16, "{args}: located at the resource");
    }
    let each = DECLARED.replace(
        "  resource list = oneNote({args}) as shape Note[] else empty() keep",
        "  resource list = oneNote(n.title) for n in first key=n.title as shape Note[] keep",
    );
    assert_ne!(each, DECLARED);
    let error = contract::compile(&each).unwrap_err();
    assert_eq!(error.id, "lower-resource-keep-identity");
    assert!(error.message.contains("each element"), "{}", error.message);
}

const SECRET: &str = "routes nav
  notes \"/\"

type Note = {
  title: string,
}

source mine() as shape Note[]
  url \"https://notes.example/mine\"
{headers}
component App
  resource own = mine() as shape Note[] else empty() keep
  view
    text \"Notes\"
";

/// `keep` on a declared source whose request names a secret is refused at the build, located at
/// the resource line, with the fix: an answer fetched with a secret needs account keying.
fn refuses_a_kept_secret(headers: &str) {
    let src = SECRET.replace("{headers}", headers);
    assert!(
        contract::compile(&src.replace(" keep\n", "\n")).is_ok(),
        "{headers}"
    );
    let error = contract::compile(&src).unwrap_err();
    assert_eq!(error.id, "lower-resource-keep-secret", "{headers}");
    let line = src
        .lines()
        .position(|l| l.contains("resource own"))
        .unwrap()
        + 1;
    assert_eq!(
        error.span.line as usize, line,
        "{headers}: located at the resource"
    );
    for words in ["`own`", "`token`", "account keying", "LLP 1172.009 step 3"] {
        assert!(error.message.contains(words), "{words}: {}", error.message);
    }
}

/// The plan an old account's in-flight reply needs, to be shown under the new account's token.
#[test]
fn keep_is_refused_on_a_request_authorized_by_a_secret() {
    refuses_a_kept_secret("  header \"Authorization\" \"Bearer {secret:token}\"\n");
}

/// The plan a peer's token rotation needs: the secret named in any header, beside others.
#[test]
fn keep_is_refused_whichever_header_names_the_secret() {
    refuses_a_kept_secret(
        "  header \"Accept\" \"application/json\"\n  header \"X-Account\" \"id {secret:token} v1\"\n",
    );
}

/// The plan a locked launch needs to show an account's answer: a request a presence secret
/// authorizes. Without a secret there is no account to lock out of a kept answer.
#[test]
fn keep_is_refused_on_a_request_a_presence_secret_authorizes() {
    refuses_a_kept_secret("  header \"Authorization\" \"{secret:token}\"\n");
}

const LAUNCH: &str = "routes nav
  notes \"/\"
    note \"/notes/:id\"

type Note = {
  title: string,
}

type Size = {
  width: number,
}

source oneNote(id: string) as shape Note[]
  url \"https://notes.example/notes/{id}\"

component App
  state draft = \"\"
  derive open = top(nav).params.id
  derive clock = performanceNow().toString()
  resource roll = diceRoll() as shape number
  derive rolled = roll.toString()
  resource size = exactViewport() as shape Size
  derive wide = size.width.toString()
  derive drafted = draft
  resource list = {call} as shape Note[] else empty() keep
  view
    text \"Notes\"
";

/// Everything a launch feeds a kept request (its arguments, each `with` parameter and its gate)
/// is a literal, the router's fields, or a derive or pure function of those: an allow list, so
/// the clock, a random source, a surface fact and a state are refused, directly and through a
/// derive, located at the resource.
#[test]
fn a_kept_request_reads_only_literals_the_router_and_pure_functions_of_them() {
    for call in [
        "oneNote(\"1\")",
        "oneNote(open)",
        "oneNote(top(nav).params.id.trim().toLowerCase())",
        "oneNote() with open",
        "oneNote(open) when open != \"\"",
    ] {
        let src = LAUNCH.replace("{call}", call);
        let plan = contract::compile(&src).unwrap_or_else(|e| panic!("{call}: {e:?}"));
        assert!(plan.resources.iter().any(|r| r.keep), "{call}");
    }
    for (call, reads) in [
        ("oneNote(performanceNow().toString())", "performanceNow"),
        ("oneNote(clock)", "performanceNow"),
        ("oneNote(roll.toString())", "roll"),
        ("oneNote(rolled)", "roll"),
        ("oneNote(size.width.toString())", "size"),
        ("oneNote(wide)", "size"),
        ("oneNote(draft)", "draft"),
        ("oneNote(drafted)", "draft"),
        ("oneNote() with clock", "performanceNow"),
        ("oneNote(open) when clock != \"\"", "performanceNow"),
    ] {
        let src = LAUNCH.replace("{call}", call);
        let error = contract::compile(&src).unwrap_err();
        assert_eq!(
            error.id, "lower-resource-keep-identity",
            "{call}: {error:?}"
        );
        assert!(error.message.contains(reads), "{call}: {}", error.message);
        let line = src
            .lines()
            .position(|l| l.contains("resource list"))
            .unwrap()
            + 1;
        assert_eq!(
            error.span.line as usize, line,
            "{call}: located at the resource"
        );
    }
}

#[test]
fn keep_refuses_mutating_http_and_admits_readonly_graphql_post_1240_002() {
    let mutating_post = "type Item = {
  id: string,
}

source createItem() as shape Item
  method \"POST\"
  url \"https://api.example/items\"

component App
  resource item = createItem() as shape Item else empty() keep
  view
    text item.id
";
    let err = contract::compile(mutating_post).unwrap_err();
    assert_eq!(err.id, "lower-resource-keep-method", "{err:?}");

    let graphql_mutation = "type Item = {
  id: string,
}

api g:
  url \"https://api.example/graphql\"
  method \"POST\"
  body json
  source mutGql(query: string) -> Item:
    pointer \"/data\"

component App:
  resource item = g.mutGql(\"mutation M { createItem { id } }\") else empty() keep
  view:
    text item.id
";
    let err = contract::compile(graphql_mutation).unwrap_err();
    assert_eq!(err.id, "lower-resource-keep-method", "{err:?}");

    let graphql_query = "type Item = {
  id: string,
}

api g:
  url \"https://api.example/graphql\"
  method \"POST\"
  body json
  source readGql(query: string) -> Item:
    pointer \"/data\"

fn q() -> string = \"query Q { item { id } }\"

component App:
  resource item = g.readGql(q()) else empty() keep
  view:
    text item.id
";
    let plan = contract::compile(graphql_query).unwrap();
    assert!(plan.resources.iter().any(|r| r.keep));
}

/// An app with `partition account keep-sealed` may declare `keep` on a secret-bearing resource
/// gated on `exactAccount()`, while non-account-partitioned apps remain refused with
/// `lower-resource-keep-secret` (LLP 1172.009 step 3).
#[test]
fn keep_on_secret_source_admits_under_account_partition_and_refuses_non_account_gate() {
    let dir = std::env::temp_dir().join(format!("exact_keep_secret_acct_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/account/app.json"),
    )
    .unwrap();
    std::fs::write(dir.join("app.json"), &manifest).unwrap();
    let account_app = r#"type Note = {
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

component Notebook:
  resource account = exactAccount() as shape Account
  resource profile = whoAmI() when account.state == "signed-in" as shape Profile else empty(subject="") keep
  view:
    column:
      text profile.subject
      list virtualized=true height=384 estimated-item-height=48:
        for n in notes:
          row height=48:
            text n.title
"#;
    let app_path = dir.join("app.contract");
    std::fs::write(&app_path, account_app).unwrap();
    let compiled = contract::compile_path_collection_mapped(&app_path)
        .expect("account-partitioned secret keep compiles");
    let plan = compiled.plan.plan();
    let profile = plan
        .resources
        .iter()
        .find(|r| plan.str(r.name) == "profile")
        .expect("profile resource");
    assert!(profile.keep, "profile resource must be marked keep");

    // W1 seed: passing `account.subject` as a request argument (not just the `when` gate) is
    // still refused because launch identity before network relies only on account_key + literals/router.
    let arg_seed = r#"type Note = {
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

source whoAmI(sub: string) -> Profile:
  url "http://127.0.0.1:8787/api/me/{sub}"
  header "Authorization" "Bearer {secret:auth.access_token}"

collection notes: Note key id origin:
  order (id)
  partition account keep-sealed

component Notebook:
  resource account = exactAccount() as shape Account
  resource profile = whoAmI(account.subject) when account.state == "signed-in" as shape Profile else empty(subject="") keep
  view:
    column:
      text profile.subject
      list virtualized=true height=384 estimated-item-height=48:
        for n in notes:
          row height=48:
            text n.title
"#;
    std::fs::write(&app_path, arg_seed).unwrap();
    let err = match contract::compile_path_collection_mapped(&app_path) {
        Ok(_) => panic!("passing account.subject in args must be refused"),
        Err(e) => e,
    };
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(err.id, "lower-resource-keep-identity", "{err:?}");
}
