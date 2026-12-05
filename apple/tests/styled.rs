//! The C boundary carries each resolved run and the paragraph strut.
use exact_apple_session::{links::Registry, PlatformStyledMeasure, Session};
use exact_engine_api::{Engine, Metrics};
use exact_scene::{MeasureParagraph, MeasureRun};
use std::slice;

unsafe extern "C" fn capture(
    runs: *const MeasureRun,
    count: usize,
    paragraph: *const MeasureParagraph,
    bytes: *const u8,
    len: usize,
    _width: f32,
    out: *mut Metrics,
) {
    let runs = slice::from_raw_parts(runs, count);
    let bytes = slice::from_raw_parts(bytes, len);
    let text =
        |r: &MeasureRun| &bytes[r.text_offset as usize..(r.text_offset + r.text_count) as usize];
    let good = count == 1
        && text(&runs[0]) == b"large"
        && runs[0].style.size == 28.
        && runs[0].style.weight == 700
        && runs[0].style.spacing == 2.
        && runs[0].style.line_height_set == 1
        && (runs[0].style.line_height - 35.).abs() < 0.01
        && (*paragraph).strut.size == 28.;
    *out = Metrics {
        width: if good { 93. } else { f32::NAN },
        height: 34.,
        baseline: 24.,
    };
}

#[test]
fn every_run_reaches_the_c_callback() {
    let source = r#"component App
  view
    row
      text "large" font-size=28 font-weight=700 letter-spacing=2 line-height="35px"
"#;
    let plan = contract::compile(source).unwrap().encode();
    let mut session = Session::boot_styled::<true>(
        &plan,
        1,
        390.,
        800.,
        17.,
        Box::new(PlatformStyledMeasure(capture)),
        Registry::all(),
    )
    .unwrap();
    let rev = session.engine().unwrap().take_revision().unwrap().unwrap();
    assert!(
        rev.nodes.iter().any(|n| (n.width - 93.).abs() < 0.01),
        "styled callback metrics did not reach layout: {:?}",
        rev.nodes
    );
}
