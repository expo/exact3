//! W1 soundness tests for `LLP 1229.001` D4.2 (`clamp` `lo_max <= hi_min`,
//! typed `.length` non-negativity, and `.scalars`/`.utf16Length`/`.utf8Bytes`).

use contract_syntax::parse;

fn check(src: &str) -> Result<(), Vec<String>> {
    let file = parse(src).map_err(|e| vec![format!("{e:?}")])?;
    contract_types::check_all(&file, false, |_| true, None)
        .map(|_| ())
        .map_err(|es| {
            es.into_iter()
                .map(|e| format!("{}: {}", e.id, e.message))
                .collect()
        })
}

#[test]
fn llp1229_001_s2_sound_clamp_and_typed_record_length_refusal() {
    // 1. Overlapping/inverted clamp bounds (`lo ∈ [5, 20]`, `hi ∈ [0, 10]`, so lo_max=20 > hi_min=0):
    //    `clamp(0, lo, hi)` MUST NOT be proved to lie in `0..10` (it can return 15 when lo=15, hi=2!).
    let bad_clamp = r#"
fn clampTest(lo: number where 5..20, hi: number where 0..10): number where 0..10 =
  clamp(0, lo, hi)

component App
  view
    text "ok"
"#;
    let errs = check(bad_clamp).expect_err("unsound clamp(0, lo∈[5,20], hi∈[0,10]) must fail");
    assert!(
        errs.iter().any(|e| e.contains("refinement")),
        "expected refinement refusal for unsound clamp, got {errs:?}"
    );

    // 2. Non-overlapping ordered bounds (`lo ∈ [5, 10]`, `hi ∈ [10, 20]`, lo_max=10 <= hi_min=10):
    //    `clamp(x, lo, hi)` IS soundly proved to lie in `5..20`!
    let good_clamp = r#"
fn safeClamp(x: number, lo: number where 5..10, hi: number where 10..20): number where 5..20 =
  clamp(x, lo, hi)

component App
  view
    text "ok"
"#;
    check(good_clamp).expect("sound ordered clamp(x, 5..10, 10..20) must prove 5..20");

    // 3. Arbitrary record field `m.length` MUST NOT be assumed >= 0!
    let bad_record_length = r#"
shape Meter
  length: number

fn mustBeNonNeg(m: Meter): number where 0..100 = m.length

component App
  view
    text "ok"
"#;
    let errs = check(bad_record_length)
        .expect_err("arbitrary record field `m.length` must NOT be assumed >= 0");
    assert!(
        errs.iter().any(|e| e.contains("refinement")),
        "expected refinement refusal for arbitrary record .length, got {errs:?}"
    );

    // 3. Genuine `list.length` (from bounded list `string[64]` or `list`) IS proved >= 0 (<= 64).
    let good_bounded_list_len = r#"
fn lenOf(xs: string[64]): number where 0..64 = xs.length

component App
  view
    text "ok"
"#;
    check(good_bounded_list_len).expect("bounded list .length must prove 0..64");
}
