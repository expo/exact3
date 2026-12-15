use super::*;

const CREDENTIALED: &str = "type Profile = {\n  subject: string,\n}\nsource whoAmI() -> Profile:\n  url \"https://example.test/me\"\n  header \"Authorization\" \"Bearer {secret:auth.token}\"\ncomponent App:\n  resource profile = whoAmI() as shape Profile\n  view:\n    text profile.subject\n";

/// The account requests row, and so account classification, is linked only for a plan that
/// needs it, after the requests row: Notes calls the requests row alone.
#[test]
fn only_a_plan_that_needs_classification_selects_the_account_requests_row() {
    let root = crate::root();
    let notes = contract::compile_path_mapped(&root.join("apps/notes/app.contract"))
        .unwrap()
        .0;
    let credentialed = contract::compile(CREDENTIALED).unwrap();
    for (plan, account) in [(notes, false), (credentialed, true)] {
        assert_eq!(plan.needs_account_classification(), account);
        let (header, source) = swift(&plan.encode()).unwrap();
        assert_account_rows(&header, &source, account);
    }
    for (app, account) in [
        ("apps/notes/fixtures/local/app.contract", false),
        ("contract/tests/fixtures/account/app.contract", true),
    ] {
        let compiled = contract::compile_path_collection_mapped(&root.join(app)).unwrap();
        assert_eq!(compiled.plan.plan().needs_account_classification(), account);
        let ((header, source), _) = swift_origin_registry(&compiled.envelope).unwrap();
        let rows =
            "    exact_origin_links_requests(links)\n    exact_origin_links_requests_account(links)\n";
        assert_eq!(source.contains(rows), account, "{app}: {source}");
        assert_eq!(source.contains("requests_account"), account, "{app}");
        assert_eq!(
            header.contains("void exact_origin_links_requests_account(void *);"),
            account,
            "{app}"
        );
    }
}

/// The ordinary registry's request rows: the account row after the requests
/// row exactly when the plan needs classification.
fn assert_account_rows(header: &str, source: &str, account: bool) {
    let rows = "    exact_links_requests(links)\n    exact_links_requests_account(links)\n";
    assert!(
        source.contains("    exact_links_requests(links)\n"),
        "{source}"
    );
    assert_eq!(source.contains(rows), account, "{source}");
    assert_eq!(source.contains("requests_account"), account, "{source}");
    assert_eq!(header.contains("exact_links_requests_account"), account);
}

/// The seed: the account row selected wherever the requests row is, as a
/// table row without its filter selects it. The check above refuses Notes.
#[test]
fn the_row_check_refuses_an_unfiltered_account_requests_row() {
    let notes = contract::compile_path_mapped(&crate::root().join("apps/notes/app.contract"))
        .unwrap()
        .0;
    let required = required_links(&notes.encode()).unwrap();
    let mut seeded = required_rows(&required);
    assert!(!seeded.contains(&"requests_account"));
    let at = seeded.iter().position(|row| *row == "requests").unwrap() + 1;
    seeded.insert(at, "requests_account");
    let (header, source) = emit(&seeded, accessibility(&notes)).unwrap();
    let refused = std::panic::catch_unwind(|| assert_account_rows(&header, &source, false))
        .expect_err("the row check must refuse the unfiltered row");
    let message = refused.downcast_ref::<String>().unwrap();
    assert!(message.contains("requests_account"), "{message}");
}
