use super::*;
use super::{
    closure::{analyse, close_with, Free},
    policy::inline_scripts,
};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn seeded_nested_closure_above_4096_and_body_span_above_225_are_refused() {
    let pct = check_chunk_ratchets(
        10_000,
        &[
            FunctionSpan {
                nested: false,
                bytes: 8_000,
            },
            FunctionSpan {
                nested: true,
                bytes: 1_500,
            },
        ],
    )
    .unwrap();
    assert!(pct <= MAX_BODY_SPAN_RATIO_PERCENT);

    assert!(matches!(
        check_chunk_ratchets(
            10_000,
            &[FunctionSpan {
                nested: true,
                bytes: 4_096
            }]
        ),
        Err(ChunkRatchetError::UnHoistedNestedClosure { bytes: 4_096, .. })
    ));

    assert!(matches!(
        check_chunk_ratchets(
            1_000,
            &[
                FunctionSpan {
                    nested: true,
                    bytes: 1_200
                },
                FunctionSpan {
                    nested: true,
                    bytes: 1_200
                },
            ]
        ),
        Err(ChunkRatchetError::BodySpanRatioExceeded { .. })
    ));
}

/// Closes three templates, one writing a name another reads, counting analyses.
fn counted(
    close: impl Fn(
        &BTreeMap<String, String>,
        &str,
        &mut dyn FnMut(&str, &BTreeSet<String>) -> Result<Free, String>,
    ) -> Result<(BTreeMap<String, String>, String), String>,
) -> (usize, BTreeMap<String, String>, String) {
    let templates: BTreeMap<_, _> = [
        ("a", "()=>[n,k]"),
        ("b", "()=>{n=k+1;return []}"),
        ("c", "()=>({n,k})"),
    ]
    .map(|(name, text)| (name.to_owned(), text.to_owned()))
    .into();
    let mut count = 0;
    let mut analysed = |chunk: &str, bound: &BTreeSet<String>| {
        count += 1;
        analyse(chunk, bound)
    };
    let (modules, context) = close(&templates, "function s(){let n=0,k=2}", &mut analysed).unwrap();
    (count, modules, context)
}

#[test]
fn each_template_is_analysed_once_and_closed_over_every_template_s_writes() {
    let (count, modules, context) = counted(|t, s, a| close_with(t, s, a));
    assert_eq!(count, 3, "one analysis per template");
    assert_eq!(
        modules["a"],
        "export default $c=>{const{k}=$c;return ()=>[$c.n,k]}"
    );
    assert_eq!(
        modules["b"],
        "export default $c=>{const{k}=$c;return ()=>{$c.n=k+1;return []}}"
    );
    assert_eq!(
        modules["c"],
        "export default $c=>{const{k}=$c;return ()=>({n:$c.n,k})}"
    );
    assert_eq!(context, "{get n(){return n},set n($v){n=$v},k}");
}

#[test]
fn the_analysis_count_refuses_a_closing_that_analyses_each_template_twice() {
    let (count, ..) = counted(|t, s, a| {
        for template in t.values() {
            a(template, &BTreeSet::new())?;
        }
        close_with(t, s, a)
    });
    assert_ne!(count, 3, "the seed analyses each template twice");
}

#[test]
fn a_policy_names_every_inline_script_of_the_finished_document_and_nothing_else() {
    let html = concat!(
        "<!doctype html><html><head><style>a::after{content:'<script>no</script>'}</style>",
        "<script>scheme()</script><title><script>no</script></title></head><body>",
        "<!-- <script>no</script> --><p title=\"<script>no</script>\">a < b</p>",
        "<script type=\"application/json\">{\"no\":1}</script><script src=\"/x.js\"></script>",
        "<script>boot()</script><script type=\"importmap\">{}</script>",
        "<SCRIPT type='module'>tabs()</SCRIPT></body></html>",
    );
    let found = inline_scripts(html).unwrap();
    assert_eq!(found, ["scheme()", "boot()", "{}", "tabs()"]);
    // A script added after the boot is named too: a policy taken before it was would
    // block it.
    let files = BTreeMap::from([("a.html".to_string(), html.as_bytes().to_vec())]);
    let policy = policies(
        &["a.html".into()],
        &files,
        &Default::default(),
        false,
        false,
    )
    .unwrap();
    for script in found {
        let digest = inline_digest(script.as_bytes());
        assert!(
            policy["a.html"].as_str().unwrap().contains(&digest),
            "{script}"
        );
    }
    for unclosed in ["<script>x", "<!-- x", "<p title=\"x>"] {
        assert!(inline_scripts(unclosed).is_err(), "{unclosed}");
    }
}

#[test]
fn seeded_csp_forbids_unsafe_eval_blob_and_header_injection() {
    // Canonical base64 of SHA-256("") = 47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=
    let digest = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
    let plain = build_document_csp(&[digest], ChunkCapabilities::default()).unwrap();
    assert_eq!(
        plain,
        format!("script-src 'self' 'sha256-{digest}'; worker-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'")
    );
    assert!(!plain.contains("unsafe-eval"));
    assert!(!plain.contains("unsafe-inline"));
    assert!(!plain.contains("blob:"));

    // CSP directive injection, short/non-canonical base64, and URL-safe chars must be refused.
    for bad in [
        "abc' 'unsafe-inline",
        "",
        "=",
        "abc123==",
        // Non-zero padding bits in 43rd char ('V' has bit 0 set vs 'U').
        "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFV=",
        // URL-safe `-` / `_` instead of standard base64 `+` / `/`.
        "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU=",
    ] {
        assert_eq!(
            build_document_csp(&[digest, bad], ChunkCapabilities::default()),
            Err(CspError::InvalidDigest),
            "must refuse invalid SHA-256 base64 digest: {bad}"
        );
    }

    let data_app = build_document_csp(
        &[digest],
        // The public struct keeps its two fields, so existing struct literals still build.
        ChunkCapabilities {
            links_wasm: true,
            links_verified_workers: true,
        },
    )
    .unwrap();
    assert_eq!(
        data_app,
        format!("script-src 'self' 'sha256-{digest}' 'wasm-unsafe-eval'; worker-src blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'self'")
    );
    let script_directive = data_app.split(';').next().unwrap();
    assert!(!script_directive.contains("blob:"));

    let with_grants = build_document_csp_with_connect(
        &[digest],
        ChunkCapabilities {
            links_wasm: false,
            links_verified_workers: true,
        },
        &[
            "https://api.notes.example",
            "wss://sync.notes.example",
            "https://api.notes.example",
        ],
    )
    .unwrap();
    assert_eq!(
        with_grants,
        format!(
            "script-src 'self' 'sha256-{digest}'; worker-src blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'self'; connect-src 'self' https://api.notes.example wss://sync.notes.example"
        )
    );
    for bad_origin in [
        "*",
        "https://*",
        "https://api.example; script-src 'unsafe-inline'",
        "javascript:alert(1)",
        "https://api.example/path",
        "data:text/plain,hi",
        "",
    ] {
        assert_eq!(
            build_document_csp_with_connect(&[digest], ChunkCapabilities::default(), &[bad_origin]),
            Err(CspError::InvalidDigest),
            "must refuse unsafe connect-src origin: {bad_origin}"
        );
    }
}

#[test]
fn seeded_csp_v2_handles_zero_script_hashed_styles_and_strict_frame_origins() {
    let digest = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
    let static_page = build_document_csp_v2(&DocumentCspPolicy::default()).unwrap();
    assert_eq!(
        static_page,
        "script-src 'none'; style-src 'self'; frame-src 'none'; worker-src 'none'; object-src 'none'; base-uri 'none'; frame-ancestors 'self'"
    );

    let streamed = build_document_csp_v2(&DocumentCspPolicy {
        inline_script_digests: &[digest],
        allow_self_scripts: true,
        inline_style_digests: &[digest],
        frame_origins: &["https://sandbox.app.example"],
        caps: ChunkCapabilities::default(),
    })
    .unwrap();
    assert!(streamed.contains(&format!("script-src 'self' 'sha256-{digest}'")));
    assert!(streamed.contains(&format!("style-src 'self' 'sha256-{digest}'")));
    assert!(streamed.contains("frame-src https://sandbox.app.example;"));
    assert!(!streamed.contains("unsafe-inline"));
    assert!(!streamed.contains("unsafe-eval"));

    for bad_origin in [
        "http://sandbox.app.example",
        "https://sandbox.app.example/path",
        "https://*.app.example",
        "https://sandbox.app.example; script-src 'unsafe-inline'",
        "javascript:alert(1)",
        "https://",
        "https://sandbox.app.example:99999",
    ] {
        assert_eq!(
            build_document_csp_v2(&DocumentCspPolicy {
                frame_origins: &[bad_origin],
                ..Default::default()
            }),
            Err(CspError::InvalidFrameOrigin),
            "must refuse unsafe frame-src origin: {bad_origin}"
        );
    }
    assert_eq!(
        build_document_csp_v2(&DocumentCspPolicy {
            inline_style_digests: &["bad' 'unsafe-inline"],
            ..Default::default()
        }),
        Err(CspError::InvalidDigest)
    );
}

#[test]
fn chunk_api_fits_its_source_ceiling() {
    let lines = include_str!("chunk_api.rs").lines().count();
    assert!(
        lines <= 180,
        "LLP 1191 S3 limits the chunk API to 180 lines, found {lines}"
    );
}
