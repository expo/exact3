use super::*;
#[test]
fn a_publication_folds_colours_and_the_inverse_without_lowering_logic() {
    let dir = std::env::temp_dir().join(format!("ios-fold-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("app.contract");
    fs::write(
        &source,
        "component App\n  view\n    text \"a\" color=\"ink\"\n",
    )
    .unwrap();
    let initial = "forma t\n\ntheme\n  ink = #1d4ed8  scheme=fixed\n";
    fs::write(source.with_extension("forma"), initial).unwrap();
    let original = contract::compile_path(&source).unwrap();
    fs::write(dir.join("hello.plan"), original.encode()).unwrap();
    for value in ["#b91c1c", "#1d4ed8"] {
        let (text, bytes, _) = prepare(&dir, &source, None, "ink", value).unwrap();
        let mut compile_session = contract::CompileSession::new();
        compile_session
            .set_design_overlay(Some((source.with_extension("forma"), text.clone().into())));
        let rebuilt = compile_session.compile_path(&source).unwrap();
        let folded = Plan::decode(&bytes.unwrap()).unwrap();
        assert_eq!(folded.structure(), original.structure());
        for (a, b) in folded.theme.iter().zip(&rebuilt.theme) {
            assert_eq!(folded.str(a.value), rebuilt.str(b.value));
        }
        fs::write(source.with_extension("forma"), text).unwrap();
        assert!(prepare(&dir, &source, None, "ink", value)
            .unwrap()
            .1
            .is_none());
    }
    assert!(prepare(&dir, &source, None, "ink", "12px").is_err());
    assert!(prepare(&dir, &source, None, "absent", "#ffffff").is_err());
    fs::write(
        source.with_extension("forma"),
        "forma t\n\ntheme\n  ink = light-dark(#111111, #eeeeee)\n",
    )
    .unwrap();
    assert!(
        prepare(&dir, &source, None, "ink", "light-dark(#222222, #dddddd)")
            .unwrap()
            .1
            .is_none()
    );
    fs::remove_dir_all(dir).unwrap();
}
