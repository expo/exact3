use super::*;

#[test]
fn root_relative_box_math_tracks_the_body_through_both_resize_paths() {
    let plan = compile(
        r#"component App:
  view:
    column width="100%" font-size=11:
      view testId="reference" height="2rem"
      view testId="sum" height="calc(2rem + 3px)"
      view testId="mixed" width="calc(50% - 1rem)" height=10
      view testId="adaptive" margin-top="clamp(8px, calc(100vh - 16rem - 160px), 20px)" height=10
      view testId="cap" height="min(40px, 2rem)"
"#,
    );
    let mut sample = sample_at(390., 844.);
    sample.font = 17.;
    let mut engine = CoreEngine::new(&plan, 1, host(sample.viewport())).unwrap();
    engine.open("/").unwrap();
    let mut scene = Snapshot::default();
    for (step, size) in [17., 25.5, 53., 17.].into_iter().enumerate() {
        sample.font = size;
        if step != 0 {
            let result = if step == 2 {
                engine.resize_with_sample(sample)
            } else {
                engine.resize(sample.viewport())
            };
            assert_eq!(result, Verdict::Accepted);
        }
        sync_snapshot(&mut engine, &mut scene);
        let mut frame = |id| node_frame(&mut engine, &scene, id);
        let reference = frame("reference").3;
        assert_eq!(reference, size * 2.);
        assert_eq!(frame("sum").3, reference + 3.);
        let mixed = frame("mixed");
        assert_eq!(mixed.2, 195. - size);
        assert_eq!(
            frame("adaptive").1 - mixed.1 - mixed.3,
            (844. - 16. * size - 160.).clamp(8., 20.)
        );
        assert_eq!(frame("cap").3, reference.min(40.));
    }
}
