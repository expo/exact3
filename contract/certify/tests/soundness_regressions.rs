//! Regression tests for `contract-certify` and `contract-certify-validator` soundness.

use contract_certify::{certify_property, requires_discharged, CertVerdict};
use contract_certify_validator::{
    validate, ArithOp, CertNode, Certificate, SafeArithCheck, VarDomain, SAFE_INT_MAX,
};
use std::collections::BTreeSet;

fn parse_and_expand(src: &str) -> (contract_syntax::File, contract_syntax::Expanded) {
    let file = contract_syntax::parse(src).expect("parse");
    let expanded = contract_syntax::inline::expand(&file).expect("expand");
    (file, expanded)
}

#[test]
fn requires_discharged_inspects_stmt_match_arms() {
    let src = r#"
enum Mode = A | B

component App:
  state mode: Mode = Mode.A
  state n: number = 0
  after "helper" "nonneg":
    expect n >= 0
  action helper:
    requires n >= 10
    requires n <= 100
    n = n - 1
  action safe:
    if n >= 10 && n <= 100:
      helper()
  action unsafeAct:
    match mode:
      A:
        helper()
      B:
        let _x = 0
  view:
    column:
      button press=safe:
        text "safe"
      button press=unsafeAct:
        text "unsafe"
"#;
    let (file, expanded) = parse_and_expand(src);
    let comp = &file.components[0];
    let helper = comp.actions.iter().find(|a| a.name == "helper").unwrap();
    assert!(
        !requires_discharged(comp, helper),
        "unguarded call to `helper()` inside `Stmt::MatchArms` must prevent requires discharge"
    );
    let verdict = certify_property(
        &file,
        &expanded,
        comp,
        &comp.properties[0],
        &BTreeSet::new(),
    );
    assert!(
        matches!(verdict, CertVerdict::Unknown { .. }),
        "certify_property must not return Checked when MatchArms calls helper without discharging requires: {verdict:?}"
    );
}

#[test]
fn const_mul_var_checks_rhs_interval_and_rejects_safe_int_overflow() {
    let src = r#"
component App:
  state x: number = 0
  after "scale" "nonneg":
    expect x >= 0
  action scale:
    if x >= 0:
      if x <= 9007199254740991:
        x = 3 * x
  view:
    text `${x}`
"#;
    let (file, expanded) = parse_and_expand(src);
    let comp = &file.components[0];
    let verdict = certify_property(
        &file,
        &expanded,
        comp,
        &comp.properties[0],
        &BTreeSet::new(),
    );
    assert!(
        matches!(verdict, CertVerdict::Unknown { ref reason, .. } if reason.contains("2^53")),
        "`3 * x` with x in [0, 2^53-1] must return Unknown for binary64 safe-integer overflow, got {verdict:?}"
    );

    // Bounded `3 * x` with x in [0, 100] certifies cleanly.
    let bounded = r#"
component App:
  state x: number = 0
  always "nonneg":
    expect x >= 0
  action scale:
    if x >= 0:
      if x <= 100:
        x = 3 * x
  view:
    text `${x}`
"#;
    let (bf, be) = parse_and_expand(bounded);
    let bcomp = &bf.components[0];
    let bverdict = certify_property(&bf, &be, bcomp, &bcomp.properties[0], &BTreeSet::new());
    assert!(
        matches!(bverdict, CertVerdict::Checked { .. }),
        "bounded `3 * x` must certify Checked, got {bverdict:?}"
    );
}

#[test]
fn validator_rejects_safe_arith_bounds_tighter_than_domain() {
    let bogus = Certificate {
        obligation: "bogus".into(),
        ir_digest: "ir".into(),
        claim_digest: "claim".into(),
        step_limit: 100,
        checker_version: 1,
        domains: vec![VarDomain {
            name: "pre_x".into(),
            proven_finite: true,
            proven_integral: true,
            bounds: Some((0, SAFE_INT_MAX)),
        }],
        base_ineqs: vec![],
        base_bools: vec![("$t".into(), true), ("$t".into(), false)],
        base_eqs: vec![],
        base_neqs: vec![],
        root: CertNode::SafeArith(
            vec![SafeArithCheck {
                op: ArithOp::MulConst(3),
                lhs_var: "pre_x".into(),
                rhs_var: None,
                lhs: (3, 3),
                rhs: (3, 3),
                out: (9, 9),
            }],
            Box::new(CertNode::BoolContradiction("$t".into())),
        ),
    };
    let err =
        validate(&bogus).expect_err("validator must reject SafeArithCheck tighter than domain");
    assert!(
        err.0.contains("tighter than"),
        "unexpected validation error: {err}"
    );
}
