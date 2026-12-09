use exact_engine_api::Viewport;

/// Refused URLs, each carrying "private" past its scheme, and how a
/// refusal must name each.
fn refused() -> Vec<(String, &'static str)> {
    let long = "a".repeat(65);
    vec![
        ("unknown:/route?token=private".into(), "unknown:"),
        ("JavaScript:alert('private')".into(), "javascript:"),
        ("demo:\0private".into(), "demo:"),
        ("/route?token=private".into(), "a URL with no scheme"),
        ("not a url: private".into(), "a URL with no scheme"),
        ("1x:private".into(), "a URL with no scheme"),
        // Leading C0 controls and spaces go, as the URL parser strips them.
        (" \t\n\u{1}unknown:/private".into(), "unknown:"),
        (
            format!("{}:private", &long[..64]),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:",
        ),
        (
            format!("{long}:private"),
            "a URL whose scheme is longer than 64 characters",
        ),
        (
            format!("{}:private", "x".repeat(4 << 20)),
            "a URL whose scheme is longer than 64 characters",
        ),
    ]
}

/// The URLs `named` names otherwise than by their scheme alone (each up to
/// its first 80 characters).
fn misnamed(named: fn(&str) -> String) -> Vec<String> {
    refused()
        .into_iter()
        .filter(|(url, want)| {
            let got = named(url);
            got != *want || got.contains("private")
        })
        .map(|(url, _)| url.chars().take(80).collect())
        .collect()
}

/// Seeds the check refuses: the whole URL, the URL without its query, and
/// the scheme as it was named before, whole and after no leading text.
#[test]
fn seeded_url_namings_that_keep_the_url_are_refused() {
    assert_eq!(misnamed(|u| u.to_owned()).len(), refused().len());
    let without_query = misnamed(|u| u.split('?').next().unwrap_or("").to_owned());
    assert_eq!(without_query.len(), refused().len());
    fn unbounded(url: &str) -> String {
        let scheme = url.split_once(':').map(|(s, _)| s).filter(|s| {
            let mut chars = s.chars();
            chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        });
        scheme.map_or_else(
            || "a URL with no scheme".to_owned(),
            |s| format!("{}:", s.to_ascii_lowercase()),
        )
    }
    let misnamed = misnamed(unbounded);
    assert_eq!(misnamed.len(), 3, "{misnamed:?}");
    assert!(misnamed[0].starts_with(" \t\n\u{1}unknown:"));
    assert!(misnamed[1..]
        .iter()
        .all(|u| u.starts_with(&"a".repeat(65)) || u.starts_with('x')));
}

/// A window that refuses a URL names its scheme and none of its path or
/// query, whether it refuses at boot or on a later open.
#[test]
fn a_refused_url_is_named_by_its_scheme_alone() {
    assert_eq!(misnamed(super::url_named), Vec::<String>::new());
    let cases = refused();
    let plan = contract::compile("component App\n  view\n    text \"x\"\n").expect("compiles");
    let bytes = plan.encode();
    for (url, named) in cases {
        let app = super::AndroidApp::from_bytes(&bytes).expect("decodes");
        let viewport = Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        };
        let insets = crate::SafeAreaInsets::default();
        let refused = crate::Session::new_in_app(
            &app,
            1,
            true,
            false,
            &url,
            None,
            viewport,
            insets,
            crate::FixedMeasure,
            || {},
        )
        .err()
        .expect("a plan without routes refuses the URL");
        assert!(refused.contains(named), "{refused}");
        assert!(
            !refused.contains("private") && refused.len() < 400,
            "{refused}"
        );
        let mut session = crate::Session::new_in_app(
            &app,
            2,
            true,
            false,
            "/",
            None,
            viewport,
            insets,
            crate::FixedMeasure,
            || {},
        )
        .expect("opens /");
        assert!(!session.open_url(&url));
        assert!(session.error.contains(named), "{}", session.error);
        assert!(
            !session.error.contains("private") && session.error.len() < 400,
            "{}",
            session.error
        );
    }
}
